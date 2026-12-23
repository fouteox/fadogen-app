use super::*;
/// The highest major the current platform's metadata serves for a service,
/// `None` when it serves none at all.
pub(super) fn highest_served_major(
    metadata: &ServicesMetadata,
    service_type: ServiceType,
) -> Option<String> {
    metadata
        .get(service_type.as_str())?
        .keys()
        .max_by_key(|major| major.parse::<u32>().unwrap_or(0))
        .cloned()
}

/// The major a member actually comes back on, once the platform's metadata
/// has had its say: the one it runs when that is served, the highest one
/// served otherwise, `None` when this platform serves that engine nothing.
/// Anything but the member's own major warns: the rule of same version no
/// longer holds, so its data stays in the pod (ADR 0025).
fn served_major(
    metadata: &ServicesMetadata,
    service_type: ServiceType,
    major: String,
    warnings: &mut Vec<NativePlanWarning>,
) -> Option<String> {
    if metadata
        .get(service_type.as_str())
        .is_some_and(|majors| majors.contains_key(&major))
    {
        return Some(major);
    }
    let fallback = highest_served_major(metadata, service_type);
    warnings.push(NativePlanWarning::MemberMajorUnavailable {
        service: service_type,
        major,
        fallback: fallback.clone(),
    });
    fallback
}

/// How a member comes back native: the instance it joins, and the port it
/// joins it on.
struct MemberPlan {
    install: Option<NativeInstall>,
    port: u16,
}

/// Where a member of `service_type` at `major` comes back, among the
/// installed services, following the three cases of ADR 0025: an instance
/// of that major on `env_port` asks for nothing, one listening elsewhere
/// moves the project's address, and none at all installs, on `env_port`
/// when it is free, on the next free port otherwise. A port another process
/// listens on is not free, whether or not Fadogen knows that process.
fn plan_member(
    inputs: &NativePlanInputs<'_>,
    service_type: ServiceType,
    major: &str,
    env_port: u16,
    planned: &[NativeInstall],
) -> MemberPlan {
    let installed = inputs.installed;
    let of_major =
        |service: &&ServiceVersion| service.service_type == service_type && service.major == major;

    if let Some(instance) = installed
        .iter()
        .filter(of_major)
        .min_by_key(|s| s.port != env_port)
    {
        return MemberPlan {
            install: None,
            port: instance.port,
        };
    }
    let used: Vec<_> = installed
        .iter()
        .map(|s| s.port)
        .chain(planned.iter().map(|s| s.port))
        .chain(inputs.listening.iter().copied())
        .collect();
    let port = if used.contains(&env_port) {
        next_free_port(service_type.default_port(), &used)
    } else {
        env_port
    };
    MemberPlan {
        install: Some(NativeInstall {
            service_type,
            major: major.to_string(),
            port,
        }),
        port,
    }
}

/// One stateful member as the plan takes it in hand: what it runs, where
/// its `.env` addresses it, and how that address is spelled.
struct MemberRequest<'a> {
    service_type: ServiceType,
    major: String,
    /// The port the project's `.env` currently names.
    env_port: u16,
    port_key: PortKey,
    /// This member's connection spelled as a URL on a given port, for the
    /// keys that carry one.
    url: &'a dyn Fn(u16) -> String,
}

/// The `.env` write that moves a member to `port`, in the shape the key
/// carrying that port takes: the split key on its own, or the whole URL
/// rebuilt around the new port, which is what the creation writes and what
/// the PHP member is pinned to, both on 127.0.0.1.
///
/// `None` when the key cannot be rewritten without dropping what the
/// derivation does not read; the caller warns instead.
fn env_write(member: &MemberRequest<'_>, port: u16) -> Option<EnvWrite> {
    match member.port_key {
        PortKey::Split(key) => Some(EnvWrite {
            key: key.to_string(),
            value: port.to_string(),
            port,
        }),
        PortKey::Url(key) => Some(EnvWrite {
            key: key.to_string(),
            value: (member.url)(port),
            port,
        }),
        PortKey::MessengerDsn => None,
    }
}

/// One member's half of the plan: the major this platform actually serves,
/// where that member comes back, and the `.env` write that follows it.
/// Answers the instance it comes back to, `None` when this platform serves
/// that engine nothing.
fn plan_stateful_member(
    inputs: &NativePlanInputs<'_>,
    member: MemberRequest<'_>,
    plan: &mut NativeSwitchPlan,
) -> Option<Destination> {
    let major = served_major(
        inputs.metadata,
        member.service_type,
        member.major.clone(),
        &mut plan.warnings,
    )?;
    let resolved = plan_member(
        inputs,
        member.service_type,
        &major,
        member.env_port,
        &plan.installs,
    );
    let destination = Destination {
        major: major.clone(),
        port: resolved.port,
    };
    plan.installs.extend(resolved.install);
    plan.instances
        .push(ServiceVersion::make_id(member.service_type, &major));
    if resolved.port == member.env_port {
        return Some(destination);
    }
    match env_write(&member, resolved.port) {
        Some(write) => plan.env_writes.push(write),
        None => plan.warnings.push(NativePlanWarning::PortNotWritable {
            service: member.service_type,
            port: resolved.port,
        }),
    }
    Some(destination)
}

/// The native instance a member comes back to.
struct Destination {
    major: String,
    port: u16,
}

/// Warns when the copy of the database member is about to replace a
/// database other native projects address. Nothing to say when nothing is
/// copied: a member never filled, or one whose major does not come back.
fn warn_of_a_shared_database(
    inputs: &NativePlanInputs<'_>,
    database: &DerivedDatabase,
    destination: &Destination,
    plan: &mut NativeSwitchPlan,
) {
    let crosses = !inputs.copy_due.database
        && inputs
            .deposited_database
            .as_ref()
            .is_some_and(|(engine, major)| {
                *engine == database.engine && *major == destination.major
            });
    if !crosses {
        return;
    }
    let projects: Vec<String> = inputs
        .neighbours
        .iter()
        .filter(|neighbour| {
            neighbour.engine == database.engine
                && neighbour.port == destination.port
                && neighbour.database == database.database
        })
        .map(|neighbour| neighbour.project.clone())
        .collect();
    if !projects.is_empty() {
        plan.warnings.push(NativePlanWarning::SharedDatabase {
            service: native_link::database_service_type(database.engine),
            database: database.database.clone(),
            projects,
        });
    }
}

pub(super) fn plan(inputs: &NativePlanInputs<'_>, plan: &mut NativeSwitchPlan) {
    if let Some(database) = &inputs.derived.database {
        let service_type = native_link::database_service_type(database.engine);
        if inputs.copy_due.database {
            plan.warnings.push(NativePlanWarning::MemberNeverFilled {
                service: service_type,
            });
        }
        let destination = plan_stateful_member(
            inputs,
            MemberRequest {
                service_type,
                // The deposited member is the data: its own major is what
                // the project must come back on, and only a project with
                // no member yet falls back to its native instance, the
                // same answer the pod resolution reads (ADR 0025).
                major: native_link::database_major(
                    inputs.installed,
                    database.engine,
                    database.port,
                    inputs.deposited_database.as_ref(),
                ),
                env_port: database.port,
                port_key: database.port_key,
                url: &|port| database.connection_url(port),
            },
            plan,
        );
        if let Some(destination) = destination {
            warn_of_a_shared_database(inputs, database, &destination, plan);
        }
    }
    if let Some(cache) = &inputs.derived.cache {
        // No birth choice here: a project coming back native was born long
        // ago, and its engine is settled by its deposit, by its native
        // instance only when it has none.
        let (engine, major) = native_link::resolve_cache(
            inputs.installed,
            cache.port,
            inputs.deposited_cache.as_ref(),
            None,
        );
        // The keys of a Redis or Valkey instance carry no project of
        // their own: their prefix is the only thing that does, and a
        // project whose configuration gives them none crosses with none of
        // them, in either direction.
        if cache.prefixes == CachePrefixes::Unknown {
            plan.warnings.push(NativePlanWarning::CachePrefixesUnknown);
        }
        let mut service_type = native_link::cache_service_type(engine);
        let mut major = major;
        // Valkey has no binary on every platform the metadata serves. The
        // `.env` says `redis` either way, so only the port can move: the
        // project comes back on a native Redis instead.
        if highest_served_major(inputs.metadata, service_type).is_none()
            && let Some(fallback_major) = highest_served_major(inputs.metadata, ServiceType::Redis)
        {
            service_type = ServiceType::Redis;
            major = fallback_major;
        }
        // Whatever led here, a member the pod does not run is a member its
        // keys cannot be copied into: the deposit is what the pod runs, and
        // the copy only crosses between the same version (ADR 0025).
        if let Some((pod_engine, pod_major)) = &inputs.deposited_cache {
            let pod_service = native_link::cache_service_type(*pod_engine);
            if pod_service != service_type || *pod_major != major {
                plan.warnings.push(NativePlanWarning::CacheNotCopied {
                    pod_service,
                    pod_major: pod_major.clone(),
                    native_service: service_type,
                    native_major: major.clone(),
                });
            }
        }
        if inputs.copy_due.cache {
            plan.warnings.push(NativePlanWarning::MemberNeverFilled {
                service: service_type,
            });
        }
        plan_stateful_member(
            inputs,
            MemberRequest {
                service_type,
                major,
                env_port: cache.port,
                port_key: cache.port_key,
                url: &|port| cache.connection_url(port),
            },
            plan,
        );
    }
}
