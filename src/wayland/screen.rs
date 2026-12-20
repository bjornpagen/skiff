//! Wayland dynamic display resolution and fractional HiDPI scaling via
//! `zwlr_output_manager_v1` (`wayland_protocols_wlr::output_management::v1`).
//!
//! Honors exact [`DisplayWish`] geometry including fractional `scale_120 / 120.0` on
//! headless/virtual outputs (Sway, Labwc, Hyprland, wlroots compositors), and degrades
//! gracefully to read-only `wl_output` size reporting on compositors without
//! `zwlr_output_manager_v1`.

pub use crate::backend::fit_display_size as fit;
#[cfg(target_os = "linux")]
use crate::protocol::DisplayWish;

/// Default maximum display envelope advertised to AV1 level selection on virtual Wayland
/// outputs (matches 4K landscape, iPad Pro portrait/landscape, and MacBook Pro Retina).
pub const DEFAULT_MAX_SHAPE: (u32, u32) = (3840, 3840);

/// Converts `DisplayWish::scale_120()` (120 = 1.0x, 180 = 1.5x, 240 = 2.0x) to Wayland
/// `wl_fixed` floating-point output scale.
pub fn scale_from_120(scale_120: u32) -> f64 {
    f64::from(scale_120.max(1)) / 120.0
}

/// Pure summary of a Wayland output head used for deterministic target-head selection.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadSummary {
    pub name: String,
    pub enabled: bool,
    pub finished: bool,
}

/// Chooses the target output head to resize: prefers an enabled `HEADLESS-*` / virtual
/// head, then the first enabled non-finished head, then the first non-finished head.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub fn select_head_index(heads: &[HeadSummary]) -> Option<usize> {
    if let Some(i) = heads.iter().position(|h| {
        !h.finished
            && h.enabled
            && (h.name.starts_with("HEADLESS-") || h.name.starts_with("VIRTUAL-"))
    }) {
        return Some(i);
    }
    if let Some(i) = heads.iter().position(|h| !h.finished && h.enabled) {
        return Some(i);
    }
    heads.iter().position(|h| !h.finished)
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::backend::{BackendError, WaylandBackendError};
    use crate::wayland::{connect_wayland, pack_size};
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use wayland_client::backend::ObjectId;
    use wayland_client::globals::{registry_queue_init, GlobalListContents};
    use wayland_client::protocol::{wl_output, wl_registry};
    use wayland_client::{
        event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
    };
    use wayland_protocols_wlr::output_management::v1::client::{
        zwlr_output_configuration_head_v1, zwlr_output_configuration_v1, zwlr_output_head_v1,
        zwlr_output_manager_v1, zwlr_output_mode_v1,
    };

    #[derive(Clone)]
    struct ModeInfo {
        proxy: zwlr_output_mode_v1::ZwlrOutputModeV1,
        width: u32,
        height: u32,
        refresh_mhz: i32,
        preferred: bool,
        finished: bool,
    }

    struct HeadInfo {
        proxy: zwlr_output_head_v1::ZwlrOutputHeadV1,
        name: String,
        enabled: bool,
        finished: bool,
        current_mode: Option<ObjectId>,
        modes: Vec<ObjectId>,
        position: (i32, i32),
        transform: wl_output::Transform,
        scale: f64,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum ConfigResult {
        Pending,
        Succeeded,
        Failed,
        Cancelled,
    }

    struct ScreenState {
        heads: Vec<HeadInfo>,
        modes: HashMap<ObjectId, ModeInfo>,
        serial: u32,
        done_seen: bool,
        config_result: ConfigResult,
        fallback_output_size: (u32, u32),
    }

    impl ScreenState {
        fn new() -> Self {
            Self {
                heads: Vec::new(),
                modes: HashMap::new(),
                serial: 0,
                done_seen: false,
                config_result: ConfigResult::Pending,
                fallback_output_size: (1920, 1080),
            }
        }

        fn target_head_index(&self) -> Option<usize> {
            let summaries: Vec<HeadSummary> = self
                .heads
                .iter()
                .map(|h| HeadSummary {
                    name: h.name.clone(),
                    enabled: h.enabled,
                    finished: h.finished,
                })
                .collect();
            select_head_index(&summaries)
        }

        fn current_target_size(&self) -> (u32, u32) {
            if let Some(idx) = self.target_head_index() {
                let head = &self.heads[idx];
                if let Some(mode_id) = &head.current_mode {
                    if let Some(m) = self.modes.get(mode_id) {
                        if m.width > 0 && m.height > 0 {
                            return (m.width, m.height);
                        }
                    }
                }
            }
            self.fallback_output_size
        }
    }

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for ScreenState {
        fn event(
            _state: &mut Self,
            _proxy: &wl_registry::WlRegistry,
            _event: wl_registry::Event,
            _data: &GlobalListContents,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<wl_output::WlOutput, ()> for ScreenState {
        fn event(
            state: &mut Self,
            _proxy: &wl_output::WlOutput,
            event: wl_output::Event,
            _data: &(),
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
            if let wl_output::Event::Mode {
                flags: WEnum::Value(f),
                width,
                height,
                ..
            } = event
            {
                if f.contains(wl_output::Mode::Current) && width > 0 && height > 0 {
                    state.fallback_output_size = (width as u32, height as u32);
                }
            }
        }
    }

    impl Dispatch<zwlr_output_manager_v1::ZwlrOutputManagerV1, ()> for ScreenState {
        fn event(
            state: &mut Self,
            _proxy: &zwlr_output_manager_v1::ZwlrOutputManagerV1,
            event: zwlr_output_manager_v1::Event,
            _data: &(),
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
            match event {
                zwlr_output_manager_v1::Event::Head { head } => {
                    state.heads.push(HeadInfo {
                        proxy: head,
                        name: String::new(),
                        enabled: false,
                        finished: false,
                        current_mode: None,
                        modes: Vec::new(),
                        position: (0, 0),
                        transform: wl_output::Transform::Normal,
                        scale: 1.0,
                    });
                }
                zwlr_output_manager_v1::Event::Done { serial } => {
                    state.serial = serial;
                    state.done_seen = true;
                }
                zwlr_output_manager_v1::Event::Finished => {}
                _ => {}
            }
        }

        event_created_child!(ScreenState, zwlr_output_manager_v1::ZwlrOutputManagerV1, [
            zwlr_output_manager_v1::EVT_HEAD_OPCODE => (zwlr_output_head_v1::ZwlrOutputHeadV1, ()),
        ]);
    }

    impl Dispatch<zwlr_output_head_v1::ZwlrOutputHeadV1, ()> for ScreenState {
        fn event(
            state: &mut Self,
            proxy: &zwlr_output_head_v1::ZwlrOutputHeadV1,
            event: zwlr_output_head_v1::Event,
            _data: &(),
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
            let Some(head) = state.heads.iter_mut().find(|h| h.proxy == *proxy) else {
                return;
            };
            match event {
                zwlr_output_head_v1::Event::Name { name } => head.name = name,
                zwlr_output_head_v1::Event::Enabled { enabled } => head.enabled = enabled != 0,
                zwlr_output_head_v1::Event::Mode { mode } => {
                    let id = mode.id();
                    head.modes.push(id.clone());
                    state.modes.insert(
                        id,
                        ModeInfo {
                            proxy: mode,
                            width: 0,
                            height: 0,
                            refresh_mhz: 0,
                            preferred: false,
                            finished: false,
                        },
                    );
                }
                zwlr_output_head_v1::Event::CurrentMode { mode } => {
                    head.current_mode = Some(mode.id());
                }
                zwlr_output_head_v1::Event::Position { x, y } => head.position = (x, y),
                zwlr_output_head_v1::Event::Transform { transform } => match transform {
                    WEnum::Value(t) => head.transform = t,
                    WEnum::Unknown(_) => {}
                },
                zwlr_output_head_v1::Event::Scale { scale } => head.scale = scale,
                zwlr_output_head_v1::Event::Finished => {
                    head.finished = true;
                    if proxy.version() >= 3 {
                        proxy.release();
                    }
                }
                zwlr_output_head_v1::Event::Description { .. }
                | zwlr_output_head_v1::Event::PhysicalSize { .. }
                | zwlr_output_head_v1::Event::Make { .. }
                | zwlr_output_head_v1::Event::Model { .. }
                | zwlr_output_head_v1::Event::SerialNumber { .. }
                | zwlr_output_head_v1::Event::AdaptiveSync { .. } => {}
                _ => {}
            }
        }

        event_created_child!(ScreenState, zwlr_output_head_v1::ZwlrOutputHeadV1, [
            zwlr_output_head_v1::EVT_MODE_OPCODE => (zwlr_output_mode_v1::ZwlrOutputModeV1, ()),
        ]);
    }

    impl Dispatch<zwlr_output_mode_v1::ZwlrOutputModeV1, ()> for ScreenState {
        fn event(
            state: &mut Self,
            proxy: &zwlr_output_mode_v1::ZwlrOutputModeV1,
            event: zwlr_output_mode_v1::Event,
            _data: &(),
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
            let Some(mode) = state.modes.get_mut(&proxy.id()) else {
                return;
            };
            match event {
                zwlr_output_mode_v1::Event::Size { width, height } => {
                    if width > 0 && height > 0 {
                        mode.width = width as u32;
                        mode.height = height as u32;
                    }
                }
                zwlr_output_mode_v1::Event::Refresh { refresh } => mode.refresh_mhz = refresh,
                zwlr_output_mode_v1::Event::Preferred => mode.preferred = true,
                zwlr_output_mode_v1::Event::Finished => {
                    mode.finished = true;
                    if proxy.version() >= 3 {
                        proxy.release();
                    }
                }
                _ => {}
            }
        }
    }

    impl Dispatch<zwlr_output_configuration_v1::ZwlrOutputConfigurationV1, ()> for ScreenState {
        fn event(
            state: &mut Self,
            _proxy: &zwlr_output_configuration_v1::ZwlrOutputConfigurationV1,
            event: zwlr_output_configuration_v1::Event,
            _data: &(),
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
            match event {
                zwlr_output_configuration_v1::Event::Succeeded => {
                    state.config_result = ConfigResult::Succeeded;
                }
                zwlr_output_configuration_v1::Event::Failed => {
                    state.config_result = ConfigResult::Failed;
                }
                zwlr_output_configuration_v1::Event::Cancelled => {
                    state.config_result = ConfigResult::Cancelled;
                }
                _ => {}
            }
        }
    }

    impl Dispatch<zwlr_output_configuration_head_v1::ZwlrOutputConfigurationHeadV1, ()>
        for ScreenState
    {
        fn event(
            _state: &mut Self,
            _proxy: &zwlr_output_configuration_head_v1::ZwlrOutputConfigurationHeadV1,
            _event: zwlr_output_configuration_head_v1::Event,
            _data: &(),
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
        }
    }

    /// Wayland dynamic output manager implementing [`crate::backend::Resize`].
    pub struct WaylandScreen {
        _conn: Connection,
        queue: EventQueue<ScreenState>,
        state: ScreenState,
        manager: Option<zwlr_output_manager_v1::ZwlrOutputManagerV1>,
        _output: Option<wl_output::WlOutput>,
        max: (u32, u32),
        shared_size: Arc<AtomicU64>,
    }

    impl WaylandScreen {
        pub fn open(
            display: &str,
            shared_size: Arc<AtomicU64>,
        ) -> Result<Self, WaylandBackendError> {
            let conn = connect_wayland(display)?;
            let (globals, mut queue) =
                registry_queue_init::<ScreenState>(&conn).map_err(|source| {
                    WaylandBackendError::Registry {
                        operation: "Wayland registry",
                        source,
                    }
                })?;
            let qh = queue.handle();
            let mut state = ScreenState::new();

            let output: Option<wl_output::WlOutput> = globals.bind(&qh, 1..=4, ()).ok();
            let manager: Option<zwlr_output_manager_v1::ZwlrOutputManagerV1> =
                globals.bind(&qh, 1..=4, ()).ok();

            queue
                .roundtrip(&mut state)
                .map_err(|source| WaylandBackendError::Dispatch {
                    operation: "Wayland output roundtrip",
                    source,
                })?;
            if manager.is_some() && !state.done_seen {
                queue
                    .roundtrip(&mut state)
                    .map_err(|source| WaylandBackendError::Dispatch {
                        operation: "Wayland output manager sync",
                        source,
                    })?;
            }

            let (cw, ch) = state.current_target_size();
            shared_size.store(pack_size(cw, ch), Ordering::Relaxed);
            let max = (
                cw.max(DEFAULT_MAX_SHAPE.0).min(8_192),
                ch.max(DEFAULT_MAX_SHAPE.1).min(4_352),
            );
            if manager.is_some() {
                log::info!(
                    "Wayland zwlr_output_manager_v1 ready (current {}x{}, max {}x{})",
                    cw,
                    ch,
                    max.0,
                    max.1
                );
            } else {
                log::info!(
                    "Wayland zwlr_output_manager_v1 absent; dynamic resize read-only ({}x{})",
                    cw,
                    ch
                );
            }

            Ok(Self {
                _conn: conn,
                queue,
                state,
                manager,
                _output: output,
                max,
                shared_size,
            })
        }

        pub fn max(&self) -> (u32, u32) {
            self.max
        }

        fn apply_once(
            &mut self,
            target_w: u32,
            target_h: u32,
            refresh_mhz: i32,
            scale: f64,
        ) -> Result<ConfigResult, WaylandBackendError> {
            let Some(manager) = self.manager.clone() else {
                return Ok(ConfigResult::Succeeded);
            };
            let Some(target_idx) = self.state.target_head_index() else {
                return Err(WaylandBackendError::NoActiveHead);
            };

            let qh = self.queue.handle();
            let cfg = manager.create_configuration(self.state.serial, &qh, ());
            self.state.config_result = ConfigResult::Pending;

            for (idx, head) in self.state.heads.iter().enumerate() {
                if head.finished {
                    continue;
                }
                if idx == target_idx {
                    let ch = cfg.enable_head(&head.proxy, &qh, ());
                    let existing_mode = head.modes.iter().find_map(|id| {
                        let m = self.state.modes.get(id)?;
                        if !m.finished
                            && m.width == target_w
                            && m.height == target_h
                            && (refresh_mhz == 0 || m.refresh_mhz == refresh_mhz)
                        {
                            Some(m.proxy.clone())
                        } else {
                            None
                        }
                    });
                    if let Some(mode_proxy) = existing_mode {
                        ch.set_mode(&mode_proxy);
                    } else {
                        ch.set_custom_mode(target_w as i32, target_h as i32, refresh_mhz);
                    }
                    ch.set_position(head.position.0, head.position.1);
                    ch.set_transform(head.transform);
                    ch.set_scale(scale);
                } else if head.enabled {
                    let ch = cfg.enable_head(&head.proxy, &qh, ());
                    if let Some(mode_id) = &head.current_mode {
                        if let Some(m) = self.state.modes.get(mode_id) {
                            if !m.finished {
                                ch.set_mode(&m.proxy);
                            }
                        }
                    }
                    ch.set_position(head.position.0, head.position.1);
                    ch.set_transform(head.transform);
                    ch.set_scale(head.scale);
                } else {
                    cfg.disable_head(&head.proxy);
                }
            }

            cfg.apply();
            while self.state.config_result == ConfigResult::Pending {
                self.queue
                    .blocking_dispatch(&mut self.state)
                    .map_err(|source| WaylandBackendError::Dispatch {
                        operation: "Wayland output config dispatch",
                        source,
                    })?;
            }
            let res = self.state.config_result;
            cfg.destroy();
            let _ = self.queue.roundtrip(&mut self.state);
            Ok(res)
        }
    }

    impl crate::backend::Resize for WaylandScreen {
        fn resize(&mut self, wish: DisplayWish) -> Result<(u32, u32), String> {
            self.resize_typed(wish).map_err(|e| e.to_string())
        }

        fn resize_typed(&mut self, wish: DisplayWish) -> Result<(u32, u32), BackendError> {
            let _ = self.queue.dispatch_pending(&mut self.state);
            if self.manager.is_none() {
                return Ok(self.state.current_target_size());
            }
            let (w, h) = fit(wish, self.max);
            let scale = scale_from_120(wish.scale_120());

            if let Some(idx) = self.state.target_head_index() {
                let head = &self.state.heads[idx];
                let (cw, ch) = self.state.current_target_size();
                if head.enabled && (cw, ch) == (w, h) && (head.scale - scale).abs() < (1.0 / 256.0)
                {
                    return Ok((cw, ch));
                }
            }

            let target_refresh_mhz = (crate::video::FRAMERATE * 1000) as i32;
            let mut res = self.apply_once(w, h, target_refresh_mhz, scale)?;
            if res == ConfigResult::Cancelled {
                res = self.apply_once(w, h, target_refresh_mhz, scale)?;
            }
            if res == ConfigResult::Failed {
                // Retry with compositor-chosen refresh rate (0) for fixed-refresh outputs.
                res = self.apply_once(w, h, 0, scale)?;
            }
            let actual = self.state.current_target_size();
            self.shared_size
                .store(pack_size(actual.0, actual.1), Ordering::Relaxed);
            match res {
                ConfigResult::Succeeded => {
                    log::info!(
                        "Wayland output configured to {}x{} @ scale {:.3}",
                        actual.0,
                        actual.1,
                        scale
                    );
                    Ok(actual)
                }
                ConfigResult::Failed => Err(WaylandBackendError::ModeRejected { w, h }.into()),
                ConfigResult::Cancelled => Err(WaylandBackendError::Cancelled.into()),
                ConfigResult::Pending => unreachable!(),
            }
        }
    }

    impl Drop for WaylandScreen {
        fn drop(&mut self) {
            if let Some(mgr) = self.manager.take() {
                mgr.stop();
                let _ = self.queue.flush();
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::WaylandScreen;
