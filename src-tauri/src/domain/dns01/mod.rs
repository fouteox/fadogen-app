//! DNS-01 providers of the production Caddy, and the derivation of a
//! domain's provider from the NS records of its zone (ADR 0021).

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the site link of #261 consumes it")
)]
pub mod derivation;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the site link of #261 consumes it")
)]
pub mod nameservers;
pub mod provider;
