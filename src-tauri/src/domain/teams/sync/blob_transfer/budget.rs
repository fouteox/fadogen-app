use super::*;

impl ResponseBudget {
    pub(super) fn new(total: usize, per_signer: usize) -> Self {
        Self {
            total,
            per_signer,
            started: Instant::now(),
            spent: 0,
            spent_by_signer: HashMap::new(),
            reading: HashSet::new(),
        }
    }

    /// Spends `len` bytes of the current window for `signer`, or refuses once the signer
    /// spent its share or the window spent the whole budget. A response starting under
    /// both is answered in full, however large, so that no team blob is too large to ever
    /// be served, and it counts entirely against the window.
    pub(super) fn take(&mut self, signer: Signer, len: usize) -> bool {
        if !self.has_room(&signer) {
            return false;
        }
        *self.spent_by_signer.entry(signer).or_default() += len;
        self.spent += len;
        true
    }

    /// Whether the window still answers `signer`: neither its share nor the whole budget
    /// is spent.
    fn has_room(&mut self, signer: &Signer) -> bool {
        if self.started.elapsed() >= RESPONSE_WINDOW {
            self.started = Instant::now();
            self.spent = 0;
            self.spent_by_signer.clear();
        }
        self.spent < self.total
            && self
                .spent_by_signer
                .get(signer)
                .copied()
                .unwrap_or_default()
                < self.per_signer
    }

    /// Reserves the reading of a persisted blob of `len` bytes for `signer`, when no other
    /// request of theirs is reading one, and spends those bytes at once as [`Self::take`]
    /// does. A request arriving while the blob loads thus finds them spent, and a read that
    /// ends without an answer still costs its signer, so that cancelling reads cannot hold
    /// the window at no cost.
    fn reserve_read(&mut self, signer: &Signer, len: usize) -> bool {
        if self.reading.contains(signer) || !self.take(*signer, len) {
            return false;
        }
        self.reading.insert(*signer);
        true
    }
}

impl<'a> PersistedRead<'a> {
    /// Reserves the reading of `len` bytes for `signer`, unless
    /// [`ResponseBudget::reserve_read`] refuses.
    pub(super) fn reserve(
        budget: &'a parking_lot::Mutex<ResponseBudget>,
        signer: Signer,
        len: usize,
    ) -> Option<Self> {
        let reserved = budget.lock().reserve_read(&signer, len);
        reserved.then(|| Self { budget, signer })
    }
}

impl Drop for PersistedRead<'_> {
    fn drop(&mut self) {
        self.budget.lock().reading.remove(&self.signer);
    }
}
