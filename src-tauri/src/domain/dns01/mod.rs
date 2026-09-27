//! DNS-01 providers of the production Caddy, and the derivation of a
//! domain's provider from the NS records of its zone (ADR 0021).

pub mod binding;
pub mod derivation;
pub mod nameservers;
pub mod provider;
