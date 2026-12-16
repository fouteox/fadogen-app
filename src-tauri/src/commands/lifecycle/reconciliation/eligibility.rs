pub(super) fn needs_images(enabled: bool, restarting: bool) -> bool {
    enabled || restarting
}

pub(super) fn can_deposit(enabled: bool, ghost: bool, stale: bool) -> bool {
    !(ghost || enabled && stale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_pods_only_need_images_when_restarting() {
        assert!(!needs_images(false, false));
        assert!(needs_images(false, true));
        assert!(needs_images(true, false));
        assert!(needs_images(true, true));
    }

    #[test]
    fn stale_members_block_enabled_pods_but_ghosts_block_every_deposit() {
        assert!(can_deposit(false, false, true));
        assert!(!can_deposit(true, false, true));
        assert!(can_deposit(true, false, false));
        assert!(can_deposit(false, false, false));
        for enabled in [false, true] {
            for stale in [false, true] {
                assert!(!can_deposit(enabled, true, stale));
            }
        }
    }
}
