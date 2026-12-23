use super::{ErrorArgs, ErrorInfo, IdentityError, IntegrationError, TeamError};

impl ErrorInfo for TeamError {
    fn error_info(&self) -> (&'static str, &'static str, ErrorArgs) {
        match self {
            Self::Infra(e) => e.error_info(),
            Self::NotFound(id) => (
                "teamNotFound",
                "Team not found: {{id}}",
                ErrorArgs::Id { id: id.clone() },
            ),
            Self::MemberAlreadyExists(pk) => (
                "memberAlreadyExists",
                "Member already exists: {{publicKey}}",
                ErrorArgs::PublicKey {
                    public_key: pk.clone(),
                },
            ),
            Self::MemberNotFound(pk) => (
                "memberNotFound",
                "Member not found: {{publicKey}}",
                ErrorArgs::PublicKey {
                    public_key: pk.clone(),
                },
            ),
            Self::NotAdmin(action) => (
                "notAdmin",
                "Admin rights required for: {{action}}",
                ErrorArgs::Action {
                    action: action.clone(),
                },
            ),
            Self::CannotRemoveSelf(d) => (
                "cannotRemoveSelf",
                "Cannot remove yourself: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::LastAdmin(d) => (
                "lastAdmin",
                "Cannot remove or demote the last admin: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::NotSeniorAdmin(name) => (
                "notSeniorAdmin",
                "{{name}} is an admin you cannot remove or demote: only the founder can, or an admin closer to the founder in the chain of invitations",
                ErrorArgs::Name { name: name.clone() },
            ),
            Self::NoTeamSelected => ("noTeamSelected", "No team selected", ErrorArgs::None {}),
            Self::Invitation(d) => (
                "invitationError",
                "Invitation error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::Sync(d) => (
                "sync",
                "Sync error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::Crypto(d) => (
                "crypto",
                "Crypto error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::Crdt(d) => (
                "crdt",
                "CRDT error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::SignatureInvalid(d) => (
                "signatureInvalid",
                "Signature invalid: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::InvalidInput(d) => (
                "invalidInput",
                "Invalid input: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::Identity(d) => (
                "identity",
                "Identity error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
        }
    }
}

impl ErrorInfo for IdentityError {
    fn error_info(&self) -> (&'static str, &'static str, ErrorArgs) {
        match self {
            Self::Infra(e) => e.error_info(),
            Self::Identity(d) => (
                "identity",
                "Identity error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::Blob(d) => (
                "blob",
                "Blob error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
        }
    }
}

impl ErrorInfo for IntegrationError {
    fn error_info(&self) -> (&'static str, &'static str, ErrorArgs) {
        match self {
            Self::Infra(e) => e.error_info(),
            Self::Validation(d) => (
                "integrationValidation",
                "Integration validation failed: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::CloudProvider(d) => (
                "cloudProviderError",
                "Cloud provider error: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
            Self::InvalidInput(d) => (
                "invalidInput",
                "Invalid input: {{detail}}",
                ErrorArgs::Detail { detail: d.clone() },
            ),
        }
    }
}
