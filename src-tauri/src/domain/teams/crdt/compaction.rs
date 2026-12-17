use super::*;

/// Bounds the otherwise-unbounded growth of a long-lived team's blob: every
/// mutation appends ~one op to the Loro history, and a full [`ExportMode::Snapshot`]
/// keeps that history forever. Once the retained history exceeds
/// [`COMPACTION_TRIGGER_CHANGES`] this re-roots the snapshot SHALLOWLY, dropping
/// operations older than a retention window while preserving the exact current
/// state (and the version vector); below the threshold it returns the snapshot
/// unchanged. A single import serves both the (common) measurement and the (rare)
/// compaction, so the under-threshold path is cheap.
///
/// Crucially the compacted snapshot reports the SAME `oplog_vv` as its source
/// (shallow drops history, not the current version). It is signed at the SAME
/// version as the mutation it rides on, whose version bump still propagates it:
/// peers behind adopt it as [`Causality::RemoteNewer`] (and shrink), while an
/// up-to-date peer that already holds this version reads it as
/// [`Causality::Equal`] and keeps its copy.
///
/// A peer whose un-synced edit branched WITHIN the retained window still merges;
/// one staler than the window can no longer be merged (its ops fail to import,
/// see [`merge`]) and must re-onboard. Re-signing is the caller's responsibility:
/// the snapshot bytes change and the envelope signature covers them, so only an
/// admin may persist a compacted blob.
pub fn compact_if_oversized(snapshot: &[u8]) -> Result<Vec<u8>> {
    let doc = LoroDoc::new();
    import(&doc, snapshot)?;
    if doc.len_changes() <= COMPACTION_TRIGGER_CHANGES {
        return Ok(snapshot.to_vec());
    }
    shallow_export(&doc)
}

/// Unconditionally compacts a snapshot to a shallow one (test helper / forced
/// compaction); production uses the threshold-gated [`compact_if_oversized`].
#[cfg(test)]
pub fn compact(snapshot: &[u8]) -> Result<Vec<u8>> {
    let doc = LoroDoc::new();
    import(&doc, snapshot)?;
    shallow_export(&doc)
}

/// Number of changes in a snapshot's retained op history (test/diagnostic).
#[cfg(test)]
pub fn history_len(snapshot: &[u8]) -> Result<usize> {
    let doc = LoroDoc::new();
    import(&doc, snapshot)?;
    Ok(doc.len_changes())
}

/// Whether a snapshot's history has been compacted, i.e. Loro reports it as
/// shallow (test/diagnostic).
#[cfg(test)]
pub fn is_shallow(snapshot: &[u8]) -> Result<bool> {
    let doc = LoroDoc::new();
    import(&doc, snapshot)?;
    Ok(doc.is_shallow())
}

/// Exports `doc` as a shallow snapshot that retains only the
/// [`COMPACTION_CHANGE_WINDOW`] most-recent changes, dropping the older history.
///
/// `travel_change_ancestors` visits changes newest-first (by Lamport), so the
/// first window-many are kept and every older change is dropped WHOLE into
/// `drop_vv`. Dropping whole changes keeps the dropped set ancestor-closed, any
/// ancestor of a dropped change has a strictly lower Lamport, so it is even older
/// and also dropped, so `drop_vv` is a downward-closed version and the shallow
/// export is valid. Counting in changes (not Lamport ops) makes the window a
/// fixed number of MUTATIONS regardless of how many fields each one writes, and a
/// single oversized commit can never collapse the root onto the head.
///
/// Best-effort: if the retained changes span concurrent branches, the cut frontier
/// is multi-headed and Loro re-roots at their common ancestor, retaining more than
/// the window (the blob simply shrinks less, never a correctness issue). When
/// there is at most a window of history the cut is empty and the full history is
/// kept (a harmless no-op).
fn shallow_export(doc: &LoroDoc) -> Result<Vec<u8>> {
    let heads = doc.oplog_frontiers().to_vec();

    // Collect every change (newest-first) as (first-op id, op count).
    let mut changes: Vec<(ID, usize)> = Vec::new();
    doc.travel_change_ancestors(&heads, &mut |c: ChangeMeta| {
        changes.push((c.id, c.len));
        ControlFlow::Continue(())
    })
    .map_err(|e| TeamError::Crdt(format!("Loro change traversal failed: {e}")))?;

    if changes.len() <= COMPACTION_CHANGE_WINDOW {
        // Not enough history to drop a full window, keep everything.
        return export(doc);
    }

    // Drop every change older than the window (skip the window-many newest ones).
    let mut drop_vv = VersionVector::new();
    for (id, len) in changes.into_iter().skip(COMPACTION_CHANGE_WINDOW) {
        let last = ID::new(id.peer, id.counter + len as Counter - 1);
        drop_vv.extend_to_include_last_id(last);
    }

    let cut = doc.vv_to_frontiers(&drop_vv);
    doc.export(ExportMode::shallow_snapshot(&cut))
        .map_err(|e| TeamError::Crdt(format!("Loro shallow export failed: {e}")))
}
