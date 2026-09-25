//! Buckets of generated projects on the local Garage.

use super::bucket_name::{BucketNameRule, validate_bucket_name};
use super::initializer::{CliOutput, GarageCli, NativeCli};
use super::model::GARAGE_KEY_NAME;
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::paths;
use log::{debug, info};

/// Creates the project's bucket unless it already exists, then grants the
/// Fadogen key read, write and owner rights on it, the key imported at
/// cluster initialization, which is the one the project's `.env` carries.
///
/// Garage has no idempotent form of `bucket create`: a name that already
/// exists fails like any other error. Asking for the bucket's info tells the
/// two apart without matching the CLI's error text.
pub async fn ensure_project_bucket(bucket: &str) -> Result<()> {
    ensure_bucket_at(
        &paths::garage_binary_path()?,
        &paths::garage_config_path()?,
        bucket,
    )
    .await
}

/// The same provisioning against the node the given config describes. The
/// installation passes its own paths; a throwaway cluster passes a temporary
/// pair, which is what keeps the qualification off the user's data.
pub async fn ensure_bucket_at(
    binary_path: &std::path::Path,
    config_path: &std::path::Path,
    bucket: &str,
) -> Result<()> {
    ensure_bucket_with(
        &NativeCli {
            binary_path,
            config_path,
        },
        bucket,
    )
    .await
}

/// Creates the bucket the developer named on the native Garage, the same
/// provisioning a generation runs, once the name passes the naming rules.
pub async fn create_named_bucket(bucket: &str) -> Result<()> {
    create_bucket_with(
        &NativeCli {
            binary_path: &paths::garage_binary_path()?,
            config_path: &paths::garage_config_path()?,
        },
        bucket,
    )
    .await
}

/// Checks `bucket` against the naming rules, then provisions it through
/// `cli`. A refused name never reaches the CLI.
async fn create_bucket_with(cli: &impl GarageCli, bucket: &str) -> Result<()> {
    validate_bucket_name(bucket).map_err(|rule| refused(bucket.to_string(), rule))?;
    ensure_bucket_with(cli, bucket).await
}

/// The provisioning itself, against whatever node `cli` reaches: the native
/// installation, or the Garage member of a project pod.
pub async fn ensure_bucket_with(cli: &impl GarageCli, bucket: &str) -> Result<()> {
    let created = cli.run(&["bucket", "create", bucket]).await?;
    if !created.success {
        let existing = cli.run(&["bucket", "info", bucket]).await?;
        if !existing.success {
            return Err(command_failed("create", &created));
        }
        debug!("[Garage] Bucket '{}' already exists", bucket);
    }

    let allowed = cli
        .run(&[
            "bucket",
            "allow",
            "--read",
            "--write",
            "--owner",
            bucket,
            "--key",
            GARAGE_KEY_NAME,
        ])
        .await?;
    if !allowed.success {
        return Err(command_failed("allow", &allowed));
    }

    info!(
        "[Garage] Bucket '{}' ready for key '{}'",
        bucket, GARAGE_KEY_NAME
    );
    Ok(())
}

/// The refusal of a bucket name, one error per rule it breaks.
fn refused(name: String, rule: BucketNameRule) -> ServiceError {
    match rule {
        BucketNameRule::Length => ServiceError::BucketNameLength { name },
        BucketNameRule::Characters => ServiceError::BucketNameCharacters { name },
        BucketNameRule::Edges => ServiceError::BucketNameEdges { name },
        BucketNameRule::AdjacentPeriods => ServiceError::BucketNameAdjacentPeriods { name },
        BucketNameRule::IpAddress => ServiceError::BucketNameIpAddress { name },
        BucketNameRule::Punycode => ServiceError::BucketNamePunycode { name },
        BucketNameRule::ReservedPrefix => ServiceError::BucketNameReservedPrefix { name },
        BucketNameRule::ReservedSuffix => ServiceError::BucketNameReservedSuffix { name },
    }
}

/// Wraps a failed `garage bucket` invocation into a service error carrying its stderr.
fn command_failed(subcommand: &str, output: &CliOutput) -> ServiceError {
    ServiceError::GarageBucketFailed {
        command: subcommand.to_string(),
        detail: output.stderr.trim().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    /// A CLI that answers from a script and records every invocation.
    #[derive(Default)]
    struct ScriptedCli {
        answers: Mutex<VecDeque<bool>>,
        calls: Mutex<Vec<Vec<String>>>,
    }

    impl ScriptedCli {
        fn answering(answers: &[bool]) -> Self {
            Self {
                answers: Mutex::new(answers.iter().copied().collect()),
                calls: Mutex::default(),
            }
        }

        fn calls(&self) -> Vec<Vec<String>> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl GarageCli for ScriptedCli {
        async fn run(&self, args: &[&str]) -> Result<CliOutput> {
            self.calls
                .lock()
                .unwrap()
                .push(args.iter().map(|a| a.to_string()).collect());
            let success = self
                .answers
                .lock()
                .unwrap()
                .pop_front()
                .expect("an answer for every call");
            Ok(CliOutput {
                success,
                stdout: String::new(),
                stderr: if success {
                    String::new()
                } else {
                    "Error: refused".into()
                },
            })
        }
    }

    fn allow(bucket: &str) -> Vec<String> {
        [
            "bucket",
            "allow",
            "--read",
            "--write",
            "--owner",
            bucket,
            "--key",
            GARAGE_KEY_NAME,
        ]
        .map(String::from)
        .to_vec()
    }

    fn words(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| a.to_string()).collect()
    }

    #[tokio::test]
    async fn a_refused_name_never_reaches_the_cli() {
        let cli = ScriptedCli::default();

        let refusal = create_bucket_with(&cli, "My_Bucket").await.unwrap_err();

        assert!(matches!(
            refusal,
            ServiceError::BucketNameCharacters { ref name } if name == "My_Bucket"
        ));
        assert!(cli.calls().is_empty());
    }

    #[tokio::test]
    async fn each_broken_rule_is_refused_under_its_own_kind() {
        let mut kinds = Vec::new();
        for name in [
            "ab",
            "My_Bucket",
            "-myapp",
            "my..app",
            "192.168.5.4",
            "xn--myapp",
            "sthree-myapp",
            "myapp-s3alias",
        ] {
            let cli = ScriptedCli::default();
            let refusal = create_bucket_with(&cli, name).await.unwrap_err();
            let serialized = serde_json::to_value(crate::error::AppError::from(refusal)).unwrap();
            assert_eq!(serialized["args"], serde_json::json!({ "name": name }));
            kinds.push(serialized["kind"].as_str().unwrap().to_string());
            assert!(cli.calls().is_empty(), "{name}");
        }
        assert_eq!(
            kinds,
            [
                "bucketNameLength",
                "bucketNameCharacters",
                "bucketNameEdges",
                "bucketNameAdjacentPeriods",
                "bucketNameIpAddress",
                "bucketNamePunycode",
                "bucketNameReservedPrefix",
                "bucketNameReservedSuffix",
            ]
        );
    }

    #[tokio::test]
    async fn a_new_bucket_is_created_then_granted_to_the_key() {
        let cli = ScriptedCli::answering(&[true, true]);

        create_bucket_with(&cli, "uploads").await.unwrap();

        assert_eq!(
            cli.calls(),
            vec![words(&["bucket", "create", "uploads"]), allow("uploads")]
        );
    }

    #[tokio::test]
    async fn an_existing_bucket_is_granted_again_without_an_error() {
        let cli = ScriptedCli::answering(&[false, true, true]);

        create_bucket_with(&cli, "uploads").await.unwrap();

        assert_eq!(
            cli.calls(),
            vec![
                words(&["bucket", "create", "uploads"]),
                words(&["bucket", "info", "uploads"]),
                allow("uploads"),
            ]
        );
    }

    #[tokio::test]
    async fn a_failure_of_garage_names_the_command_and_carries_its_stderr() {
        let cli = ScriptedCli::answering(&[false, false]);

        let failure = create_bucket_with(&cli, "uploads").await.unwrap_err();

        let serialized = serde_json::to_value(crate::error::AppError::from(failure)).unwrap();
        assert_eq!(serialized["kind"], "garageBucketFailed");
        assert_eq!(
            serialized["args"],
            serde_json::json!({ "command": "create", "detail": "Error: refused" })
        );
    }
}
