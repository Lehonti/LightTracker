#[cfg(target_arch = "wasm32")]
const TRAP_PROBE_TITLE: &str = "LIGHTTRACKER_TRAP_PROBE";
#[cfg(target_arch = "wasm32")]
const TRAP_TRIGGER_BLOCK: u32 = 4;

#[derive(Debug, Default)]
pub(crate) struct TrapProbe {
    #[cfg(target_arch = "wasm32")]
    armed: bool,
    #[cfg(target_arch = "wasm32")]
    rendered_blocks: u32,
}

impl TrapProbe {
    #[cfg(target_arch = "wasm32")]
    #[must_use]
    pub(crate) fn for_title(title: &str) -> Self {
        Self {
            armed: title == TRAP_PROBE_TITLE,
            rendered_blocks: 0,
        }
    }

    // No-op off wasm32 so host `--all-features` tests never trap.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub(crate) const fn for_title(_title: &str) -> Self {
        Self {}
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn on_render_block(&mut self) {
        if self.armed {
            self.rendered_blocks = self.rendered_blocks.saturating_add(1);
            if self.rendered_blocks >= TRAP_TRIGGER_BLOCK {
                core::arch::wasm32::unreachable();
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) const fn on_render_block(&mut self) {}
}
