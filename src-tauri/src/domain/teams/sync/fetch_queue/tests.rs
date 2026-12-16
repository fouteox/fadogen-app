use super::*;

const MEMBER: Identity = [1; 32];
const OTHER: Identity = [2; 32];

fn provider(seed: u8) -> EndpointId {
    iroh::SecretKey::from_bytes(&[seed; 32]).public()
}

fn origin(identity: Identity, kind: Kind, seed: u8) -> Origin {
    Origin {
        identity,
        kind,
        provider: provider(seed),
    }
}

/// An announcement under `sequence` of the blob `blob_hash`, which stands at that version
/// too.
fn offer(sequence: u64, blob_hash: &str, sources: &[u8]) -> Offer {
    Offer {
        sequence,
        version: sequence,
        blob_hash: blob_hash.to_string(),
        size: 1_024,
        sources: sources.iter().map(|seed| provider(*seed)).collect(),
    }
}

fn seen(sequence: u64, blob_hash: &str) -> Seen {
    Seen {
        sequence,
        blob_hash: blob_hash.to_string(),
    }
}

/// The outcome of `fetch` reconciled for an announcer the listener vouches for.
fn fetched(fetch: &Fetch) -> Outcome {
    Outcome::Fetched {
        floor: Some(seen(fetch.offer.sequence, &fetch.offer.blob_hash)),
    }
}

fn one(fetches: Vec<Fetch>) -> Fetch {
    let [fetch] = fetches.try_into().unwrap();
    fetch
}

mod floors;
mod lanes;
mod refusals;
mod retries;
mod sequences;
mod tombstones;
mod versions;
