# ADR-0014: Background Work and PC Link Settings Live in Rust

- **Status:** Accepted (2026-12-26)
- **Deciders:** AnyLeap maintainers
- **Related:** [SPEC-38](../specs/SPEC-38-background-work-in-rust.md), [SPEC-37](../specs/SPEC-37-auto-link-and-saved-layout.md), [ADR-0002](0002-seamless-edge-leap-and-input-routing.md)

## Context

Automatic link, saved layouts and several notices ran in the scripts of the main window, which is hidden in the tray most of the time. Their settings lived in the window's `localStorage`, out of Rust's reach. The window could therefore never be let go, and its slowed timers delayed the work.

## Decision

1. **Work that must go on without a window belongs to the Rust process.** The window shows a snapshot and sends intentions.
2. **PC link settings are in `kvm_prefs.json`, and Rust is the only writer.** The values of 1.4.0 are taken over once; the old storage is not changed.
3. **A PC has one link at a time, and the accepting side enforces it:** a PC other than the linked one is refused, paired or not. The linked PC may always come back in.

Rejected: keeping the window alive with faster timers (memory stays in use, and settings stay out of reach); two writers for one file.

## Consequences

- **Positive:** Linking works before and without the window; the rules are tested without a browser.
- **Negative:** Going back to 1.4.0 finds the settings as they were before the update. Two PCs can no longer control the same PC at once.
- **Reversibility:** Easy while the old storage is left in place; harder once it is removed.
