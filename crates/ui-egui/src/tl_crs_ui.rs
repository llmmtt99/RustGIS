//! TL-75 Stage 2b — `TL` Ribbon coordinate-system settings and three-branch
//! import wizard UI for the branded MappaGIS host.
//!
//! This file is a brand overlay (not host source). The host patches
//! only add four call sites: `intercept` (Ribbon commands open these windows),
//! `set_map_rect` (red-frame preview geometry), `status_capsules` (read-only
//! mirror in the status bar) and `show` (windows + overlay).
//!
//! All contract rules live in the process plugin (`TL/tl-cad-sync/src/plugin/
//! ui.rs`): this UI samples the host viewport, sends JSON actions over
//! `plugin:tl-cad-sync/*`, renders the three cards and the wizard, and never
//! writes storage data itself.

use crate::theme::Tokens;
use crate::RustGisApp;
use egui::{
    Align2, Color32, Context, CornerRadius, FontId, Id, Pos2, Rect, RichText, Stroke, Ui, Window,
    pos2,
};
use rustgis_engine::geom::Coord;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};

const PLUGIN: &str = "plugin:tl-cad-sync";

#[derive(Clone, Copy, PartialEq, Eq)]
enum ImportKind {
    Remote,
    Path,
    Field,
}

impl ImportKind {
    fn command(self) -> &'static str {
        match self {
            ImportKind::Remote => "import-remote",
            ImportKind::Path => "import-path",
            ImportKind::Field => "import-field",
        }
    }

    fn default_track(self) -> &'static str {
        match self {
            ImportKind::Remote => "track_b",
            _ => "track_a",
        }
    }

    fn title(self) -> &'static str {
        match self {
            ImportKind::Remote => "导入遥感 / DEM（轨道 B 只读引用）",
            ImportKind::Path => "导入路径方案（轨道 A 归一化入库）",
            ImportKind::Field => "导入外业地物（轨道 A 归一化入库）",
        }
    }
}

enum CrsAction {
    Deformation(String),
    Preflight(String),
    Apply(String),
    MarkRecomputed,
}

enum ImportAction {
    Inspect,
    Preview(String),
    Commit,
}

enum LoopAction {
    OpenProfile,
    TowerLayout,
    RefreshStatus,
    Export,
}

struct UiState {
    open_crs: bool,
    open_import: bool,
    open_loop: bool,
    loop_align_id: String,
    loop_sheet_id: String,
    loop_dem_path: String,
    loop_drawing_dir: String,
    loop_export_dir: String,
    loop_export_stem: String,
    loop_export_format: String,
    loop_export_overwrite: bool,
    loop_backwrite: bool,
    loop_status: Value,
    loop_message: String,
    loop_error: String,
    import_kind: ImportKind,
    crs_snapshot: Value,
    crs_candidates: Value,
    crs_preflight: Option<Value>,
    crs_preflight_target: String,
    crs_deformation: Option<Value>,
    crs_target_epsg: String,
    crs_confirm_impact: bool,
    crs_pause_session: bool,
    crs_message: String,
    import_path: String,
    import_inspect: Option<Value>,
    import_preview: Option<Value>,
    import_measured: Option<Value>,
    import_commit: Option<Value>,
    import_error: String,
    import_source_epsg: String,
    import_commit_track: String,
    import_target_layer: String,
    import_user_confirmed: bool,
    import_null_ack: bool,
    import_extent_ack: bool,
}

const DEFAULT_RECOMMENDED_EPSG: u64 = 4548;
const FALLBACK_RECOMMENDED_REASON: &str = "默认推荐 CGCS2000 3° 高斯-克吕格 CM 117°E (EPSG:4548)";

#[derive(Clone, Debug, PartialEq, Eq)]
struct RenderCrsOption {
    epsg: u64,
    label: String,
    recommended: bool,
    reason: String,
}

impl RenderCrsOption {
    fn display(&self) -> String {
        if self.recommended {
            format!("推荐 · {} (EPSG:{})", self.label, self.epsg)
        } else {
            format!("{} (EPSG:{})", self.label, self.epsg)
        }
    }
}

fn default_crs_label(code: u64) -> String {
    match code {
        4548 => "CGCS2000 / 3-degree GK CM 117E".into(),
        4547 => "CGCS2000 / 3-degree GK CM 114E".into(),
        4549 => "CGCS2000 / 3-degree GK CM 120E".into(),
        4550 => "CGCS2000 / 3-degree GK CM 123E".into(),
        4546 => "CGCS2000 / 3-degree GK CM 111E".into(),
        4545 => "CGCS2000 / 3-degree GK CM 108E".into(),
        4551 => "CGCS2000 / 3-degree GK CM 126E".into(),
        4509 => "CGCS2000 / GK CM 117E".into(),
        4508 => "CGCS2000 / GK CM 111E".into(),
        4510 => "CGCS2000 / GK CM 123E".into(),
        _ => "CGCS2000 工程投影".into(),
    }
}

fn forbidden_render_epsg(code: u64) -> bool {
    matches!(code, 3857 | 4490 | 4326 | 4214 | 4610)
}

fn default_render_candidates() -> Value {
    let option = |epsg: u64, recommended: bool, reason: &str| {
        let mut v = json!({
            "epsg": epsg,
            "label": default_crs_label(epsg),
            "recommended": recommended,
        });
        if recommended {
            v["reason"] = json!(reason);
        }
        v
    };
    json!({
        "recommended_epsg": DEFAULT_RECOMMENDED_EPSG,
        "defaulted": true,
        "options": [
            option(DEFAULT_RECOMMENDED_EPSG, true, FALLBACK_RECOMMENDED_REASON),
            option(4547, false, ""),
            option(4549, false, ""),
            option(4550, false, ""),
            option(4546, false, ""),
            option(4545, false, ""),
            option(4551, false, ""),
            option(4509, false, ""),
            option(4508, false, ""),
            option(4510, false, ""),
        ],
        "storage_locked": {"epsg": 4490, "locked": true, "label": "CGCS2000 地理坐标"},
        "storage_unchanged": true,
    })
}

/// Normalize the plugin candidate response into dropdown rows: the recommended
/// entry is always first and marked, forbidden render CRS (`EPSG:3857` and
/// geographic) are dropped, and the current working CRS stays selectable.
fn render_crs_options(candidates: &Value, working_epsg: u64) -> Vec<RenderCrsOption> {
    let mut out: Vec<RenderCrsOption> = Vec::new();
    if let Some(items) = candidates.get("options").and_then(Value::as_array) {
        for item in items {
            let Some(epsg) = item.get("epsg").and_then(Value::as_u64) else {
                continue;
            };
            if epsg == 0 || forbidden_render_epsg(epsg) || out.iter().any(|o| o.epsg == epsg) {
                continue;
            }
            let label = item
                .get("label")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| default_crs_label(epsg));
            out.push(RenderCrsOption {
                epsg,
                label,
                recommended: item.get("recommended").and_then(Value::as_bool).unwrap_or(false),
                reason: item
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            });
        }
    }
    let recommended_from_field = candidates
        .get("recommended_epsg")
        .and_then(Value::as_u64)
        .filter(|c| !forbidden_render_epsg(*c));
    if let Some(pos) = out.iter().position(|o| o.recommended) {
        if pos != 0 {
            let rec = out.remove(pos);
            out.insert(0, rec);
        }
    } else if let Some(pos) = recommended_from_field
        .and_then(|code| out.iter().position(|o| o.epsg == code))
    {
        let rec = out.remove(pos);
        out.insert(0, rec);
    }
    if out.is_empty() {
        let epsg = recommended_from_field.unwrap_or(DEFAULT_RECOMMENDED_EPSG);
        out.push(RenderCrsOption {
            epsg,
            label: default_crs_label(epsg),
            recommended: true,
            reason: FALLBACK_RECOMMENDED_REASON.into(),
        });
    }
    for (idx, opt) in out.iter_mut().enumerate() {
        if idx == 0 {
            if !opt.recommended {
                opt.recommended = true;
                if opt.reason.is_empty() {
                    opt.reason = FALLBACK_RECOMMENDED_REASON.into();
                }
            }
        } else {
            opt.recommended = false;
        }
    }
    if working_epsg != 0
        && !forbidden_render_epsg(working_epsg)
        && !out.iter().any(|o| o.epsg == working_epsg)
    {
        out.push(RenderCrsOption {
            epsg: working_epsg,
            label: format!("当前工作投影（{}）", default_crs_label(working_epsg)),
            recommended: false,
            reason: String::new(),
        });
    }
    out
}

fn parse_epsg_code(text: &str) -> Option<u64> {
    target_spec(text).ok().map(|(_, _, code)| code as u64)
}

impl Default for UiState {
    fn default() -> Self {
        UiState {
            open_crs: false,
            open_import: false,
            open_loop: false,
            loop_align_id: String::new(),
            loop_sheet_id: "PS-01".into(),
            loop_dem_path: String::new(),
            loop_drawing_dir: String::new(),
            loop_export_dir: String::new(),
            loop_export_stem: String::new(),
            loop_export_format: "dxf".into(),
            loop_export_overwrite: false,
            loop_backwrite: true,
            loop_status: json!({
                "stale": false,
                "writeback_allowed": true,
                "writeback_blocked": false,
                "active_profile": null,
                "last_open_profile": null,
                "last_tower_layout": null,
                "last_export_ui": null,
                "working_crs": 4548,
                "working_crs_rev": 1,
                "calc_crs": 4548
            }),
            loop_message: String::new(),
            loop_error: String::new(),
            import_kind: ImportKind::Remote,
            crs_snapshot: json!({
                "storage_crs": {"epsg": 4490, "datum": "cgcs2000", "legacy_inferred": false},
                "working_crs": {
                    "projection": {"epsg": 4548, "kind": "projected", "datum": "cgcs2000"},
                    "working_crs_rev": 1,
                    "calc_crs": 4548
                },
                "cad_local": {
                    "origin_e_mm": 520_000_000,
                    "origin_n_mm": 3_400_000_000_i64,
                    "rotation_cdeg": 0,
                    "scale_ppm": 1_000_000
                },
                "cache": {
                    "working_crs_rev": 1,
                    "vector_otf_rev": 1,
                    "spatial_index_rev": 1,
                    "label_layout_rev": 1,
                    "raster_otf_rev": 1,
                    "profile_corridor_rev": 1,
                    "raster_refresh_pending": false,
                    "cancelled_tile_requests": 0,
                    "storage_layer_writes": 0
                },
                "profile_count": 0,
                "stale_profile_count": 0,
                "has_otf_layers": false,
                "hint": "L0 无感安全切换：底层 EPSG:4490 数据不改写"
            }),
            crs_candidates: default_render_candidates(),
            crs_preflight: None,
            crs_preflight_target: String::new(),
            crs_deformation: None,
            crs_target_epsg: "EPSG:4548".into(),
            crs_confirm_impact: false,
            crs_pause_session: false,
            crs_message: String::new(),
            import_path: String::new(),
            import_inspect: None,
            import_preview: None,
            import_measured: None,
            import_commit: None,
            import_error: String::new(),
            import_source_epsg: "EPSG:4490".into(),
            import_commit_track: "track_a".into(),
            import_target_layer: String::new(),
            import_user_confirmed: false,
            import_null_ack: false,
            import_extent_ack: false,
        }
    }
}

thread_local! {
    static STATE: RefCell<UiState> = RefCell::new(UiState::default());
    static MAP_RECT: Cell<Option<Rect>> = const { Cell::new(None) };
}

/// Patched into `ui()` around the map's CentralPanel.
pub fn set_map_rect(rect: Rect) {
    MAP_RECT.with(|r| r.set(Some(rect)));
}

/// Patched into `RustGisApp::run_by_user` before plugin dispatch: clicking
/// these `TL` Ribbon commands opens our windows instead of launching a
/// parameter-less plugin call.
pub fn intercept(app: &mut RustGisApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    if !(params.is_null() || params.as_object().is_some_and(|o| o.is_empty())) {
        return None;
    }
    match id {
        "plugin:tl-cad-sync/crs-settings" => {
            open_crs_settings(app);
            Some(Ok(Value::Null))
        }
        "plugin:tl-cad-sync/import-remote" => {
            open_import(ImportKind::Remote);
            Some(Ok(Value::Null))
        }
        "plugin:tl-cad-sync/import-path" => {
            open_import(ImportKind::Path);
            Some(Ok(Value::Null))
        }
        "plugin:tl-cad-sync/import-field" => {
            open_import(ImportKind::Field);
            Some(Ok(Value::Null))
        }
        // TL-86 Steps 5–7: the TL Ribbon entries open the profile-loop panel
        // (open-profile / tower-layout / export-ui; tl.cad.open_profile,
        // tl.sheet.export_ui via LineaCAD/tl-session and tl-sheet).
        "plugin:tl-cad-sync/open-profile"
        | "plugin:tl-cad-sync/tower-layout"
        | "plugin:tl-cad-sync/export-ui" => {
            open_loop_panel(app);
            Some(Ok(Value::Null))
        }
        _ => None,
    }
}

fn open_import(kind: ImportKind) {
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.open_import = true;
        st.open_crs = false;
        st.open_loop = false;
        st.import_kind = kind;
        st.import_inspect = None;
        st.import_preview = None;
        st.import_measured = None;
        st.import_commit = None;
        st.import_error.clear();
        st.import_user_confirmed = false;
        st.import_null_ack = false;
        st.import_extent_ack = false;
        st.import_target_layer.clear();
        st.import_source_epsg = "EPSG:4490".into();
        st.import_commit_track = kind.default_track().into();
    });
}

fn plugin(app: &mut RustGisApp, command: &str, params: Value) -> Result<Value, String> {
    app.run(&format!("{PLUGIN}/{command}"), params)
}

fn host_context(app: &RustGisApp) -> Value {
    let map = app.session.map();
    let mut ext = rustgis_engine::geom::Extent::EMPTY;
    let mut profile_count = 0u64;
    let mut has_otf_layers = false;
    for layer in &map.layers {
        if layer.raster.is_some() {
            has_otf_layers = true;
            continue;
        }
        if layer.name.eq_ignore_ascii_case("TL_PROFILE") {
            profile_count = profile_count.saturating_add(layer.dataset.features.len() as u64);
        }
        let e = layer.dataset.lonlat_extent();
        if !e.is_empty() {
            ext = ext.union(&e);
        }
    }
    let center = map.center_lonlat();
    let (lon_min, lon_max, lat) = if ext.is_empty() {
        (center.x, center.x, center.y)
    } else {
        (ext.min_x, ext.max_x, ext.center().y)
    };
    // Only a project that actually holds vector content has a meaningful
    // centre. A fresh project's camera (often 0,0) must not trigger
    // EXTENT_ANOMALY_WARN for data that is simply somewhere else in China.
    let project_center_lonlat = if ext.is_empty() {
        Value::Null
    } else {
        let c = ext.center();
        json!([c.x, c.y])
    };
    json!({
        "lon_min": lon_min,
        "lon_max": lon_max,
        "lat": lat,
        "has_profile": profile_count > 0,
        "profile_count": profile_count,
        "has_otf_layers": has_otf_layers,
        "has_active_session": false,
        "open_conflicts": 0,
        "has_unsaved_edits": false,
        "project_center_lonlat": project_center_lonlat,
    })
}

fn refresh_crs(app: &mut RustGisApp) {
    let mut ctx = host_context(app);
    ctx["action"] = json!("sync_context");
    match plugin(app, "crs-settings", ctx) {
        Ok(snapshot) => {
            STATE.with(|s| {
                let mut st = s.borrow_mut();
                st.crs_snapshot = snapshot;
            });
        }
        Err(e) => {
            STATE.with(|s| s.borrow_mut().crs_message = format!("读取工程坐标系状态失败：{e}"));
        }
    }
}

fn open_crs_settings(app: &mut RustGisApp) {
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.open_crs = true;
        st.open_import = false;
        st.open_loop = false;
        st.crs_target_epsg.clear();
        st.crs_preflight = None;
        st.crs_preflight_target.clear();
        st.crs_deformation = None;
        st.crs_confirm_impact = false;
        st.crs_pause_session = false;
        st.crs_message.clear();
    });
    refresh_crs(app);
    refresh_crs_candidates(app);
    let target = STATE.with(|s| s.borrow().crs_target_epsg.clone());
    if !target.is_empty() {
        apply_crs_action(app, CrsAction::Preflight(target.clone()));
        apply_crs_action(app, CrsAction::Deformation(target));
    }
}

fn refresh_crs_candidates(app: &mut RustGisApp) {
    let mut ctx = host_context(app);
    ctx["action"] = json!("candidates");
    match plugin(app, "crs-settings", ctx) {
        Ok(v) => STATE.with(|s| {
            let mut st = s.borrow_mut();
            st.crs_candidates = v;
            let options = render_crs_options(&st.crs_candidates, 0);
            let recommended = options
                .first()
                .map(|o| o.epsg)
                .unwrap_or(DEFAULT_RECOMMENDED_EPSG);
            let current = parse_epsg_code(&st.crs_target_epsg);
            let allowed = current.is_some_and(|code| options.iter().any(|o| o.epsg == code));
            if !allowed {
                st.crs_target_epsg = format!("EPSG:{recommended}");
            }
        }),
        Err(_) => STATE.with(|s| {
            let mut st = s.borrow_mut();
            if st.crs_target_epsg.trim().is_empty() {
                let recommended = render_crs_options(&st.crs_candidates, 0)
                    .first()
                    .map(|o| o.epsg)
                    .unwrap_or(DEFAULT_RECOMMENDED_EPSG);
                st.crs_target_epsg = format!("EPSG:{recommended}");
            }
        }),
    }
}

fn target_spec(text: &str) -> Result<(String, Value, u32), String> {
    let trimmed = text.trim();
    let digits = trimmed
        .strip_prefix("EPSG:")
        .or_else(|| trimmed.strip_prefix("epsg:"))
        .unwrap_or(trimmed)
        .trim();
    let code = digits
        .parse::<u32>()
        .map_err(|_| format!("`{text}` 不是 EPSG 代码（示例：EPSG:4548）"))?;
    if code == 0 {
        return Err("EPSG 代码必须为正整数".into());
    }
    let (kind, datum) = match code {
        4490 => ("geographic", "cgcs2000"),
        4326 => ("geographic", "wgs84"),
        4214 => ("geographic", "beijing_1954"),
        4610 => ("geographic", "xian_1980"),
        3857 => ("projected", "wgs84"),
        _ => ("projected", "cgcs2000"),
    };
    Ok((
        format!("EPSG:{code}"),
        json!({"epsg": code, "kind": kind, "datum": datum}),
        code,
    ))
}

fn source_from_epsg_text(text: &str) -> Result<Value, String> {
    let trimmed = text.trim();
    let digits = trimmed
        .strip_prefix("EPSG:")
        .or_else(|| trimmed.strip_prefix("epsg:"))
        .unwrap_or(trimmed)
        .trim();
    let code = digits
        .parse::<u32>()
        .map_err(|_| format!("源坐标系 `{text}` 无效，请输入 EPSG 代码"))?;
    if code == 0 {
        return Err("EPSG 代码必须为正整数".into());
    }
    let (datum, kind) = match code {
        4490 => ("cgcs2000", "geographic"),
        4326 => ("wgs84", "geographic"),
        4214 => ("beijing_1954", "geographic"),
        4610 => ("xian_1980", "geographic"),
        4534..=4554 | 4513..=4533 | 4502..=4512 | 4491..=4501 => ("cgcs2000", "projected"),
        32601..=32660 | 32701..=32760 | 3857 => ("wgs84", "projected"),
        _ => ("other", "projected"),
    };
    Ok(json!({
        "epsg": code,
        "datum": datum,
        "kind": kind,
        "confidence": "user_defined"
    }))
}

fn add_project_param(app: &RustGisApp, params: &mut Value) {
    if let Some(path) = app.session.path.as_ref() {
        let dir = path.parent().unwrap_or(path.as_path());
        params["project"] = json!(dir.display().to_string());
    }
}

fn datum_transform_for(source: &Value) -> &'static str {
    match source.get("datum").and_then(Value::as_str).unwrap_or("other") {
        "cgcs2000" => "none",
        "wgs84" => "null_static_approx",
        _ => "null_static_approx",
    }
}

fn issue_severity(code: &str) -> &'static str {
    match code {
        "CRS_MISSING"
        | "CRS_UNPARSEABLE"
        | "CRS_RANGE_MISMATCH"
        | "CRS_ZONE_PREFIX_MISMATCH"
        | "REPROJECT_ACCURACY_EXCEEDED"
        | "GEOM_INVALID_ALIGNMENT"
        | "STORAGE_WRITE_FAILED"
        | "CRS_INVALID_PROJECTION" => "block",
        "DATUM_TRANSFORM_REQUIRED" | "EXTENT_ANOMALY_WARN" => "strong_confirm",
        _ => "warn",
    }
}

fn level_color(t: &Tokens, level: &str) -> Color32 {
    match level {
        "L0" | "level_0" => t.green,
        "L1" | "level_1" => t.amber,
        _ => t.red,
    }
}

fn apply_crs_action(app: &mut RustGisApp, action: CrsAction) {
    match action {
        CrsAction::Deformation(text) => match target_spec(&text) {
            Ok((_, _, code)) => {
                let mut ctx = host_context(app);
                ctx["action"] = json!("deformation");
                ctx["target_epsg"] = json!(code);
                match plugin(app, "crs-settings", ctx) {
                    Ok(v) => STATE.with(|s| {
                        let mut st = s.borrow_mut();
                        if st.crs_message.is_empty() {
                            st.crs_message = format!(
                                "目标 EPSG:{code} 最大长度变形约 {} mm/km（{}，绿 ≤25 / 黄 ≤100 / 红 >100）",
                                v.get("max_deformation_mm_per_km").and_then(Value::as_i64).unwrap_or(-1),
                                v.get("tier").and_then(Value::as_str).unwrap_or("unknown")
                            );
                        }
                        st.crs_deformation = Some(v);
                    }),
                    Err(e) => STATE.with(|s| {
                        let mut st = s.borrow_mut();
                        if st.crs_message.is_empty() {
                            st.crs_message = format!("变形估算失败：{e}");
                        }
                    }),
                }
            }
            Err(e) => STATE.with(|s| {
                let mut st = s.borrow_mut();
                if st.crs_message.is_empty() {
                    st.crs_message = e;
                }
            }),
        },
        CrsAction::Preflight(text) => match target_spec(&text) {
            Ok((normalized, target, _)) => {
                let mut ctx = host_context(app);
                ctx["action"] = json!("preflight");
                ctx["target"] = target;
                match plugin(app, "crs-settings", ctx) {
                    Ok(v) => STATE.with(|s| {
                        let mut st = s.borrow_mut();
                        let level = v
                            .get("display_level")
                            .and_then(Value::as_str)
                            .unwrap_or("?")
                            .to_string();
                        let hint = v
                            .get("hint")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        st.crs_message = format!("{level} {hint}");
                        st.crs_preflight = Some(v);
                        st.crs_preflight_target = normalized;
                        st.crs_confirm_impact = false;
                        st.crs_pause_session = false;
                    }),
                    Err(e) => STATE.with(|s| {
                        let mut st = s.borrow_mut();
                        st.crs_preflight = None;
                        st.crs_preflight_target.clear();
                        st.crs_message = format!("预检失败：{e}");
                    }),
                }
            }
            Err(e) => STATE.with(|s| s.borrow_mut().crs_message = e),
        },
        CrsAction::MarkRecomputed => match plugin(app, "crs-settings", json!({"action": "mark_recomputed"})) {
            Ok(_) => {
                refresh_crs(app);
                STATE.with(|s| {
                    s.borrow_mut().crs_message = "已标记断面按当前工作投影重算，calc_crs 追平".into();
                });
            }
            Err(e) => STATE.with(|s| s.borrow_mut().crs_message = format!("标记重算失败：{e}")),
        },
        CrsAction::Apply(text) => match target_spec(&text) {
            Ok((_, target, code)) => {
                if code == 3857 || target.get("kind").and_then(Value::as_str) == Some("geographic") {
                    STATE.with(|s| {
                        s.borrow_mut().crs_message =
                            "L3 强制拒绝：EPSG:3857 与纯地理坐标系禁止作为渲染坐标系".into();
                    });
                    return;
                }
                let preflight_matches_target = STATE.with(|s| {
                    parse_epsg_code(&s.borrow().crs_preflight_target) == Some(code as u64)
                });
                if !preflight_matches_target {
                    STATE.with(|s| {
                        s.borrow_mut().crs_message =
                            "请先对当前所选渲染坐标系完成预检（L0–L3）后再应用".into();
                    });
                    return;
                }
                let (preflight_level, display_level, allowed) = STATE.with(|s| {
                    let st = s.borrow();
                    let p = st.crs_preflight.clone().unwrap_or(Value::Null);
                    (
                        p.get("level").and_then(Value::as_str).unwrap_or("level_0").to_string(),
                        p.get("display_level").and_then(Value::as_str).unwrap_or("L0").to_string(),
                        p.get("allowed").and_then(Value::as_bool).unwrap_or(false),
                    )
                });
                let (confirm, stale_rev, current_epsg) = STATE.with(|s| {
                    let st = s.borrow();
                    (
                        st.crs_confirm_impact,
                        st.crs_snapshot
                            .pointer("/working_crs/working_crs_rev")
                            .and_then(Value::as_u64)
                            .unwrap_or(1),
                        st.crs_snapshot
                            .pointer("/working_crs/projection/epsg")
                            .and_then(Value::as_u64)
                            .unwrap_or(4548),
                    )
                });
                if display_level == "L2" || display_level == "L3" || !allowed {
                    STATE.with(|s| {
                        s.borrow_mut().crs_message =
                            format!("{display_level} 强阻断/拒绝状态下不能直接切换，请先处理阻断项");
                    });
                    return;
                }
                if preflight_level == "level_1" && !confirm {
                    STATE.with(|s| {
                        s.borrow_mut().crs_message =
                            "Level 1 需先勾选「已阅读影响清单并确认重算提醒」".into();
                    });
                    return;
                }
                // Step A: sample the old viewport before any host mutation.
                let (center_ll, width_px, ground_width_mm, bearing_cdeg) = {
                    let map = app.session.map();
                    let center = map.center_lonlat();
                    let width_px = MAP_RECT
                        .with(|r| r.get().map(|x| x.width()).unwrap_or(800.0) as f64)
                        .max(1.0);
                    let width_mm = (map.ground_res() * width_px * 1000.0).round() as i64;
                    let bearing = (map.camera.bearing * 100.0).round() as i32;
                    (center, width_px, width_mm, bearing)
                };
                let params = json!({
                    "action": "set",
                    "target": target,
                    "expected_rev": stale_rev,
                    "level": preflight_level,
                    "acknowledge_recompute": preflight_level != "level_0",
                    "pause_session": false,
                    "viewport_lonlat": [center_ll.x, center_ll.y],
                    "viewport_ground_width_mm": ground_width_mm.max(1),
                    "viewport_bearing_cdeg": bearing_cdeg.clamp(-36_000, 36_000),
                    "fallback_ground_width_mm": ground_width_mm.max(1),
                });
                match plugin(app, "crs-settings", params) {
                    Ok(v) => {
                        let hint = v
                            .get("hint")
                            .and_then(Value::as_str)
                            .unwrap_or("已切换工作投影")
                            .to_string();
                        // Host-side no-jump: set the project working projection
                        // and make the map draw in it; `Map::set_projection`
                        // bridges centre and ground scale through lon/lat.
                        let _ = app.run(
                            "project.coordinateSystem",
                            json!({"crs": format!("EPSG:{code}")}),
                        );
                        let proj_err = app
                            .run("map.projection", json!({"type": format!("EPSG:{code}")}))
                            .err();
                        // Verify Step B/C/D on the live camera: same geographic
                        // centre, same ground width, no blank/NaN frame.
                        let before = {
                            let map = app.session.map();
                            map.to_lonlat(map.camera.center)
                        };
                        let shift_before = match before {
                            Some(b) => ((b.x - center_ll.x).powi(2)
                                + (b.y - center_ll.y).powi(2))
                            .sqrt(),
                            None => f64::INFINITY,
                        };
                        if !shift_before.is_finite() || shift_before > 1e-9 {
                            let restored_center = {
                                let map = app.session.map();
                                map.to_map(center_ll)
                            };
                            if let Some(c) = restored_center {
                                app.session.map_mut().camera.center = c;
                            }
                        }
                        // Restore ground width if the projection bridge drifted
                        // (only using finite positive values, never a jump).
                        let restored = {
                            let map = app.session.map();
                            let target = map.to_map(center_ll);
                            let old_width_m = ground_width_mm as f64 / 1000.0;
                            target.map(|c| {
                                let per = map.ground_per_unit(c).max(1e-9);
                                let res = old_width_m / (width_px * per);
                                (c, res)
                            })
                        };
                        if let Some((c, res)) = restored {
                            if res.is_finite() && res > 0.0 {
                                let map = app.session.map_mut();
                                map.camera.center = c;
                                map.camera.res = res;
                            }
                        }
                        let after = {
                            let map = app.session.map();
                            map.to_lonlat(map.camera.center)
                        };
                        let shift_after = match after {
                            Some(a) => ((a.x - center_ll.x).powi(2) + (a.y - center_ll.y).powi(2)).sqrt(),
                            None => f64::INFINITY,
                        };
                        refresh_crs(app);
                        STATE.with(|s| {
                            let mut st = s.borrow_mut();
                            st.crs_preflight = None;
                            st.crs_preflight_target.clear();
                            st.crs_confirm_impact = false;
                            st.crs_message = match proj_err {
                                Some(e) => format!("{hint}（画布投影应用提示：{e}；AP 跳飞校验偏移 {shift_after:.3e}°）"),
                                None => format!(
                                    "{hint}；视口防跳飞校验：中心偏移 {shift_after:.3e}° (原 EPSG:{current_epsg}, 已切 EPSG:{code})"
                                ),
                            };
                        });
                    }
                    Err(e) => STATE.with(|s| s.borrow_mut().crs_message = format!("切换失败：{e}")),
                }
            }
            Err(e) => STATE.with(|s| s.borrow_mut().crs_message = e),
        },
    }
}

fn preview_valid(preview: &Value) -> bool {
    preview.get("valid").and_then(Value::as_bool) == Some(true)
}

fn preview_issue_code(preview: &Value) -> Option<&str> {
    preview
        .get("issue")
        .filter(|i| !i.is_null())
        .and_then(|i| i.get("code"))
        .and_then(Value::as_str)
}

fn preview_requires_strong_confirm(preview: &Value) -> bool {
    preview
        .get("requires_confirmation")
        .and_then(Value::as_bool)
        == Some(true)
        || (preview_valid(preview)
            && preview
                .get("issue")
                .filter(|i| !i.is_null())
                .and_then(|i| i.get("severity"))
                .and_then(Value::as_str)
                == Some("strong_confirm"))
}

fn inspect_has_issue(inspect: &Value, code: &str) -> bool {
    inspect
        .get("issues")
        .and_then(Value::as_array)
        .is_some_and(|issues| {
            issues
                .iter()
                .any(|i| i.get("code").and_then(Value::as_str) == Some(code))
        })
}

fn needs_extent_ack(inspect: &Value, preview: &Value) -> bool {
    inspect_has_issue(inspect, "EXTENT_ANOMALY_WARN")
        || preview_issue_code(preview) == Some("EXTENT_ANOMALY_WARN")
        || preview
            .get("requires_confirmation")
            .and_then(Value::as_bool)
            == Some(true)
}

#[allow(clippy::too_many_arguments)]
fn commit_button_allowed(
    track_c: bool,
    confirmed: bool,
    preview_ok: bool,
    commit_allowed: bool,
    residual_ok: bool,
    source_ok: bool,
    datum_ack_ok: bool,
    extent_ack_needed: bool,
    extent_ack: bool,
) -> bool {
    confirmed
        && (if track_c { preview_ok } else { commit_allowed })
        && residual_ok
        && source_ok
        && datum_ack_ok
        && (!extent_ack_needed || extent_ack)
}

fn apply_import_action(app: &mut RustGisApp, action: ImportAction) {
    match action {
        ImportAction::Inspect => {
            let (kind, path, target_layer) = STATE.with(|s| {
                let st = s.borrow();
                (st.import_kind, st.import_path.trim().to_string(), st.import_target_layer.trim().to_string())
            });
            if path.is_empty() {
                STATE.with(|s| s.borrow_mut().import_error = "请先填写待导入文件路径".into());
                return;
            }
            let mut ctx = host_context(app);
            ctx["action"] = json!("inspect");
            ctx["path"] = json!(path);
            ctx["requested_track"] = json!(kind.default_track());
            if !target_layer.is_empty() {
                ctx["category_hint"] = json!(target_layer);
            }
            add_project_param(app, &mut ctx);
            match plugin(app, kind.command(), ctx) {
                Ok(v) => STATE.with(|s| {
                    let mut st = s.borrow_mut();
                    let track = v.get("track").and_then(Value::as_str).unwrap_or("track_a");
                    st.import_commit_track = if track == "track_c" {
                        kind.default_track().to_string()
                    } else {
                        track.to_string()
                    };
                    st.import_preview = None;
                    st.import_commit = None;
                    st.import_error.clear();
                    st.import_user_confirmed = false;
                    st.import_null_ack = false;
                    st.import_extent_ack = false;
                    if let Some(candidates) = v.get("suggested_candidates").and_then(Value::as_array) {
                        if let Some(first) = candidates.first().and_then(Value::as_u64) {
                            st.import_source_epsg = format!("EPSG:{first}");
                        }
                    }
                    st.import_measured = v.get("measured_residual").cloned().filter(|r| !r.is_null());
                    st.import_inspect = Some(v);
                }),
                Err(e) => STATE.with(|s| {
                    s.borrow_mut().import_error = format!("检查失败：{e}");
                    s.borrow_mut().import_inspect = None;
                }),
            }
        }
        ImportAction::Preview(epsg_text) => {
            let source = match source_from_epsg_text(&epsg_text) {
                Ok(s) => s,
                Err(e) => {
                    STATE.with(|s| s.borrow_mut().import_error = e);
                    return;
                }
            };
            let (kind, inspect, null_ack) = STATE.with(|s| {
                let st = s.borrow();
                (
                    st.import_kind,
                    st.import_inspect.clone().unwrap_or(Value::Null),
                    st.import_null_ack,
                )
            });
            let mut params = json!({
                "action": "preview",
                "source": source,
                "extent": inspect.get("extent").cloned().unwrap_or(Value::Null),
                "sample_points": inspect.get("sample_points").cloned().unwrap_or(Value::Array(Vec::new())),
                "null_approximation_acknowledged": null_ack,
            });
            if let Some(center) = host_context(app).get("project_center_lonlat").cloned() {
                params["project_center_lonlat"] = center;
            }
            match plugin(app, kind.command(), params) {
                Ok(v) => STATE.with(|s| {
                    let mut st = s.borrow_mut();
                    if let Some(residual) = v.get("residual").cloned().filter(|r| !r.is_null()) {
                        st.import_measured = Some(residual);
                    }
                    st.import_preview = Some(v);
                    st.import_error.clear();
                    st.import_user_confirmed = false;
                    st.import_extent_ack = false;
                }),
                Err(e) => STATE.with(|s| s.borrow_mut().import_error = format!("预览失败：{e}")),
            }
        }
        ImportAction::Commit => {
            let (kind, st) = STATE.with(|s| {
                let st = s.borrow();
                (
                    st.import_kind,
                    (
                        st.import_path.trim().to_string(),
                        st.import_inspect.clone().unwrap_or(Value::Null),
                        st.import_preview.clone().unwrap_or(Value::Null),
                        st.import_measured.clone().unwrap_or(Value::Null),
                        st.import_commit_track.clone(),
                        st.import_target_layer.trim().to_string(),
                        st.import_source_epsg.clone(),
                        st.import_user_confirmed,
                        st.import_null_ack,
                        st.import_extent_ack,
                    ),
                )
            });
            let (path, inspect, preview, measured, commit_track, target_layer, source_text, confirmed, null_ack, extent_ack) = st;
            if inspect.is_null() {
                STATE.with(|s| s.borrow_mut().import_error = "请先执行「检查」".into());
                return;
            }
            let inspect_track = inspect.get("track").and_then(Value::as_str).unwrap_or("track_a");
            let track = if inspect_track == "track_c" {
                commit_track.as_str()
            } else {
                inspect_track
            };
            let source = if inspect_track == "track_c" {
                match source_from_epsg_text(&source_text) {
                    Ok(s) => s,
                    Err(e) => {
                        STATE.with(|s| s.borrow_mut().import_error = e);
                        return;
                    }
                }
            } else {
                inspect.get("source").cloned().unwrap_or(Value::Null)
            };
            if !confirmed {
                STATE.with(|s| {
                    s.borrow_mut().import_error = "请先勾选显式确认项后再提交导入".into()
                });
                return;
            }
            if inspect_track == "track_c" && !preview_valid(&preview) {
                STATE.with(|s| {
                    s.borrow_mut().import_error =
                        "缺失 CRS：必须先完成候选源坐标系预览并核对红框落位（真实阻断项不可提交）".into()
                });
                return;
            }
            if needs_extent_ack(&inspect, &preview) && !extent_ack {
                STATE.with(|s| {
                    s.borrow_mut().import_error =
                        "强确认提醒（EXTENT_ANOMALY_WARN）：请核对 3° 带号与经纬度中心后勾选确认继续".into()
                });
                return;
            }
            let source_datum = source
                .get("datum")
                .and_then(Value::as_str)
                .unwrap_or("other");
            if source_datum != "cgcs2000" && source_datum != "wgs84" && !null_ack {
                STATE.with(|s| {
                    s.borrow_mut().import_error =
                        "该基准缺 3/7 参或格网参数：请勾选知情确认零偏近似后再提交".into()
                });
                return;
            }
            let mut req = json!({
                "action": "commit",
                "inspect_id": inspect.get("inspect_id").cloned().unwrap_or(Value::Null),
                "track": track,
                "source": source,
                "datum_transform": datum_transform_for(&source),
                "user_confirmed": confirmed,
                "null_approximation_acknowledged": null_ack,
                "extent_anomaly_acknowledged": extent_ack,
                "assign_tl_uuid": track == "track_a",
            });
            if track == "track_a" {
                req["target_storage_crs"] = json!({"epsg": 4490, "datum": "cgcs2000", "legacy_inferred": false});
                let residual = if !preview.is_null() && preview.get("residual").is_some_and(|r| !r.is_null()) {
                    preview.get("residual").cloned()
                } else if !measured.is_null() {
                    Some(measured)
                } else {
                    None
                };
                if let Some(r) = residual {
                    req["residual"] = r;
                }
            }
            if !target_layer.is_empty() {
                req["target_layer"] = json!(target_layer);
            }
            if !path.is_empty() {
                req["source_path"] = json!(path);
            }
            add_project_param(app, &mut req);
            match plugin(app, kind.command(), req) {
                Ok(v) => STATE.with(|s| {
                    let mut st = s.borrow_mut();
                    st.import_commit = Some(v);
                    st.import_error.clear();
                }),
                Err(e) => STATE.with(|s| {
                    s.borrow_mut().import_error = format!("提交失败：{e}");
                    s.borrow_mut().import_commit = None;
                }),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// TL-86 Steps 5–7: profile loop panel (open-profile / tower-layout /
// export-ui). The backend commands are `plugin:tl-cad-sync/open-profile`
// (tl.cad.open_profile), `plugin:tl-cad-sync/tower-layout` and
// `plugin:tl-cad-sync/export-ui` (tl.sheet.export_ui); this panel only sends
// JSON parameters and renders the readback status. It never writes files or
// storage itself.
// ---------------------------------------------------------------------------

fn uuid_like(text: &str) -> bool {
    let t = text.trim();
    t.len() == 36 && t.chars().filter(|c| *c == '-').count() == 4
}

/// Selected feature UUID on the live map (prefers `tl_uuid`, then `uuid`).
fn discover_selected_alignment(app: &RustGisApp) -> Option<String> {
    let map = app.session.map();
    for layer in &map.layers {
        if layer.raster.is_some() || layer.selection.is_empty() {
            continue;
        }
        let Some(field) = layer
            .dataset
            .fields
            .iter()
            .position(|f| f.name.eq_ignore_ascii_case("tl_uuid") || f.name.eq_ignore_ascii_case("uuid"))
        else {
            continue;
        };
        for row in &layer.selection {
            let Some(feature) = layer.dataset.features.row(*row) else {
                continue;
            };
            let text = feature.value(field).to_file_text();
            let text = text.trim();
            if uuid_like(text) {
                return Some(text.to_string());
            }
        }
    }
    None
}

fn open_loop_panel(app: &mut RustGisApp) {
    let selected = discover_selected_alignment(app);
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.open_loop = true;
        st.open_crs = false;
        st.open_import = false;
        st.loop_error.clear();
        if st.loop_align_id.trim().is_empty() {
            if let Some(uuid) = selected.clone() {
                st.loop_align_id = uuid;
            }
        }
    });
    refresh_loop_status(app);
}

fn refresh_loop_status(app: &mut RustGisApp) {
    match plugin(app, "tower-layout", json!({"action": "status"})) {
        Ok(v) => STATE.with(|s| {
            let mut st = s.borrow_mut();
            if st.loop_align_id.trim().is_empty() {
                if let Some(align) = v
                    .pointer("/active_profile/align_id")
                    .and_then(Value::as_str)
                {
                    st.loop_align_id = align.to_string();
                }
            }
            st.loop_status = v;
        }),
        Err(e) => STATE.with(|s| {
            s.borrow_mut().loop_error = format!("读取平断面闭环状态失败：{e}");
        }),
    }
}

fn loop_base_params(app: &RustGisApp) -> Value {
    let (align, sheet, dem, drawing_dir) = STATE.with(|s| {
        let st = s.borrow();
        (
            st.loop_align_id.trim().to_string(),
            st.loop_sheet_id.trim().to_string(),
            st.loop_dem_path.trim().to_string(),
            st.loop_drawing_dir.trim().to_string(),
        )
    });
    let mut params = json!({});
    if !align.is_empty() {
        params["align_id"] = json!(align);
    }
    if !sheet.is_empty() {
        params["sheet_id"] = json!(sheet);
    }
    if !dem.is_empty() {
        params["dem"] = json!(dem);
    }
    if !drawing_dir.is_empty() {
        params["drawing_dir"] = json!(drawing_dir);
    }
    add_project_param(app, &mut params);
    params
}

fn apply_loop_action(app: &mut RustGisApp, action: LoopAction) {
    match action {
        LoopAction::RefreshStatus => {}
        LoopAction::OpenProfile => {
            let mut params = loop_base_params(app);
            params["action"] = json!("open");
            params["reuse_existing_session"] = json!(true);
            match plugin(app, "open-profile", params) {
                Ok(v) => STATE.with(|s| {
                    let mut st = s.borrow_mut();
                    st.loop_error.clear();
                    st.loop_message = format!(
                        "tl.cad.open_profile：stage={} · sheet={} · session={} · pid={} · 塔 {} 基（{} 点） · {}{}",
                        v["stage"].as_str().unwrap_or("?"),
                        v["sheet_id"].as_str().unwrap_or("?"),
                        v["session_id"].as_str().unwrap_or("?"),
                        v["pid"],
                        v["tower_count"],
                        v["profile_points"],
                        v["drawing_path"].as_str().unwrap_or(""),
                        if v["reused"].as_bool().unwrap_or(false) {
                            " · 复用已有会话"
                        } else {
                            ""
                        }
                    );
                }),
                Err(e) => STATE.with(|s| {
                    s.borrow_mut().loop_error = format!("一键查看平断面失败：{e}");
                    s.borrow_mut().loop_message.clear();
                }),
            }
        }
        LoopAction::TowerLayout => {
            let backwrite = STATE.with(|s| s.borrow().loop_backwrite);
            let mut params = loop_base_params(app);
            params["action"] = json!("layout");
            params["writeback"] = json!(backwrite);
            match plugin(app, "tower-layout", params) {
                Ok(v) => STATE.with(|s| {
                    let mut st = s.borrow_mut();
                    st.loop_error.clear();
                    if v["stale"].as_bool().unwrap_or(false) {
                        st.loop_message = format!(
                            "tower-layout 已拦截陈旧断面错写：{}",
                            v["warning"].as_str().unwrap_or("")
                        );
                    } else if v["status"].as_str() == Some("ready") && v.get("open_profile").is_some() {
                        let opened = &v["open_profile"];
                        st.loop_message = format!(
                            "tower-layout 已完成初始排位：towers={} · pid={} · sheet={}",
                            opened["tower_count"], opened["pid"], opened["sheet_id"]
                        );
                    } else {
                        st.loop_message = format!(
                            "tower-layout：status={} · towers={} · writeback={} ({}) · residual={} mm · violations={}",
                            v["status"].as_str().unwrap_or("?"),
                            v["tower_count"],
                            v["writeback_performed"],
                            v["written"],
                            v["writeback_max_residual_mm"],
                            v["violation_count"]
                        );
                    }
                }),
                Err(e) => STATE.with(|s| {
                    s.borrow_mut().loop_error = format!("tower-layout 失败：{e}");
                    s.borrow_mut().loop_message.clear();
                }),
            }
        }
        LoopAction::Export => {
            let (export_dir, stem, format, overwrite, sheet) = STATE.with(|s| {
                let st = s.borrow();
                (
                    st.loop_export_dir.trim().to_string(),
                    st.loop_export_stem.trim().to_string(),
                    st.loop_export_format.clone(),
                    st.loop_export_overwrite,
                    st.loop_sheet_id.trim().to_string(),
                )
            });
            let mut params = json!({
                "action": "export",
                "format": format,
                "overwrite": overwrite,
            });
            if !sheet.is_empty() {
                params["sheet_id"] = json!(sheet);
            }
            if !export_dir.is_empty() {
                params["output_dir"] = json!(export_dir);
            }
            if !stem.is_empty() {
                params["file_stem"] = json!(stem);
            }
            match plugin(app, "export-ui", params) {
                Ok(v) => STATE.with(|s| {
                    let mut st = s.borrow_mut();
                    st.loop_error.clear();
                    if v["exported"].as_bool().unwrap_or(false) {
                        st.loop_message = format!(
                            "tl.sheet.export_ui：已通过 validate 并导出 {} → {}（{} bytes）",
                            v["format"].as_str().unwrap_or("?"),
                            v["path"].as_str().unwrap_or("?"),
                            v["bytes"]
                        );
                    } else {
                        st.loop_message = format!(
                            "tl.sheet.export_ui：导出被阻断（{} 条明细），未写残缺文件",
                            v["blocker_count"]
                        );
                    }
                }),
                Err(e) => STATE.with(|s| {
                    s.borrow_mut().loop_error = format!("导出平断面图失败：{e}");
                    s.borrow_mut().loop_message.clear();
                }),
            }
        }
    }
    refresh_loop_status(app);
}

fn show_loop_window(app: &mut RustGisApp, ctx: &Context) {
    let (
        mut open,
        mut align_id,
        mut sheet_id,
        mut dem_path,
        mut drawing_dir,
        mut export_dir,
        mut export_stem,
        mut export_format,
        mut overwrite,
        mut backwrite,
    ) = STATE.with(|s| {
        let st = s.borrow();
        (
            st.open_loop,
            st.loop_align_id.clone(),
            st.loop_sheet_id.clone(),
            st.loop_dem_path.clone(),
            st.loop_drawing_dir.clone(),
            st.loop_export_dir.clone(),
            st.loop_export_stem.clone(),
            st.loop_export_format.clone(),
            st.loop_export_overwrite,
            st.loop_backwrite,
        )
    });
    let status = STATE.with(|s| s.borrow().loop_status.clone());
    let message = STATE.with(|s| s.borrow().loop_message.clone());
    let error = STATE.with(|s| s.borrow().loop_error.clone());
    let t = Tokens::get(ctx);
    let mut action: Option<LoopAction> = None;

    let stale = status["stale"].as_bool().unwrap_or(false);
    let working_epsg = status["working_crs"].as_u64().unwrap_or(4548);
    let calc_epsg = status["calc_crs"].as_u64().unwrap_or(working_epsg);
    let active = status
        .get("active_profile")
        .filter(|v| !v.is_null())
        .cloned();
    let last_open = status
        .get("last_open_profile")
        .filter(|v| !v.is_null())
        .cloned();
    let last_layout = status
        .get("last_tower_layout")
        .filter(|v| !v.is_null())
        .cloned();
    let last_export = status
        .get("last_export_ui")
        .filter(|v| !v.is_null())
        .cloned();

    Window::new("平断面闭环（步骤 5–7）")
        .collapsible(false)
        .resizable(true)
        .default_width(640.0)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.label(
                RichText::new(
                    "TL 菜单栏 › 平断面闭环：步骤 5 一键查看平断面（LineaCAD）· 步骤 6 tower-layout 排位与回写 · 步骤 7 图形化导出平断面图",
                )
                .color(t.text_dim)
                .size(12.0),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(format!(
                    "Working EPSG:{working_epsg} · working_crs_rev={} · calc_crs=EPSG:{calc_epsg}{}",
                    status["working_crs_rev"].as_u64().unwrap_or(1),
                    if stale { "（Stale 待重算）" } else { "（已追平）" }
                ));
                if ui.button("刷新回读状态").clicked() {
                    action = Some(LoopAction::RefreshStatus);
                }
            });
            if stale {
                ui.colored_label(
                    t.amber,
                    status["stale_warning"]
                        .as_str()
                        .unwrap_or("stale profile：calc_crs != working_crs，塔位回写已阻断，请重新查看断面"),
                );
            }
            if let Some(active) = &active {
                ui.label(format!(
                    "当前断面：sheet={} · session={} · pid={} · align={}",
                    active["sheet_id"].as_str().unwrap_or("?"),
                    active["session_id"].as_str().unwrap_or("?"),
                    active["pid"],
                    active["align_id"].as_str().unwrap_or("?")
                ));
                ui.label(
                    RichText::new(format!(
                        "图纸：{} · 塔 {} 基 · 断面点 {}",
                        active["drawing_path"].as_str().unwrap_or("?"),
                        active["tower_count"],
                        active["profile_points"]
                    ))
                    .color(t.text_dim)
                    .size(11.0),
                );
            } else {
                ui.label(
                    RichText::new("尚未打开断面：先按步骤 5 执行「一键查看平断面」（tl.cad.open_profile）")
                        .color(t.text_dim)
                        .size(11.0),
                );
            }

            ui.add_space(4.0);
            card(ui, &t, "① 步骤 5 · 选路径一键查看平断面（tl.cad.open_profile → LineaCAD）", |ui| {
                ui.horizontal(|ui| {
                    ui.label("路径 UUID:");
                    ui.add(egui::TextEdit::singleline(&mut align_id).desired_width(280.0));
                    if ui.button("取当前选中路径").clicked() {
                        if let Some(uuid) = discover_selected_alignment(app) {
                            align_id = uuid;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("断面编号:");
                    ui.add(egui::TextEdit::singleline(&mut sheet_id).desired_width(100.0));
                    ui.label("DEM 路径:");
                    ui.add(egui::TextEdit::singleline(&mut dem_path).desired_width(240.0));
                });
                ui.horizontal(|ui| {
                    ui.label("图纸目录:");
                    ui.add(egui::TextEdit::singleline(&mut drawing_dir).desired_width(300.0));
                });
                ui.label(
                    RichText::new(
                        "后端经 tl.cad.open_profile 提取断面、生成平断面 DXF 并由 tl-session 拉起/复用 LineaCAD；DEM 留空时自动使用轨道 B 已导入的 DEM。",
                    )
                    .color(t.text_dim)
                    .size(11.0),
                );
                if ui.button("一键查看平断面（LineaCAD）").clicked() {
                    action = Some(LoopAction::OpenProfile);
                }
                if let Some(open_result) = &last_open {
                    let shown = open_result
                        .get("open_profile")
                        .filter(|v| v.is_object())
                        .unwrap_or(open_result);
                    if shown["status"].as_str() == Some("error") {
                        ui.colored_label(
                            t.red,
                            format!("上次 open-profile 失败：{}", shown["error"].as_str().unwrap_or("")),
                        );
                    } else {
                        ui.label(format!(
                            "回读：stage={} · sheet={} · session={} · pid={} · 塔 {} 基",
                            shown["stage"].as_str().unwrap_or("?"),
                            shown["sheet_id"].as_str().unwrap_or("?"),
                            shown["session_id"].as_str().unwrap_or("?"),
                            shown["pid"],
                            shown["tower_count"]
                        ));
                    }
                }
            });

            ui.add_space(4.0);
            card(ui, &t, "② 步骤 6 · 一键 tower-layout 排位与人工拖塔回写状态", |ui| {
                ui.checkbox(&mut backwrite, "初始排位后回写塔位到 GIS（EPSG:4490，契约 tl.tower.update / TL_TOWER）");
                ui.horizontal(|ui| {
                    if ui.button("一键 tower-layout 排位").clicked() {
                        action = Some(LoopAction::TowerLayout);
                    }
                    if ui.button("刷新状态").clicked() {
                        action = Some(LoopAction::RefreshStatus);
                    }
                });
                if let Some(layout) = &last_layout {
                    if layout.get("open_profile").is_some() {
                        let opened = &layout["open_profile"];
                        ui.colored_label(
                            t.green,
                            format!(
                                "一键排位完成：sheet={} · towers={} · pid={}",
                                opened["sheet_id"].as_str().unwrap_or("?"),
                                opened["tower_count"],
                                opened["pid"]
                            ),
                        );
                    } else if layout["status"].as_str() == Some("stale_blocked") {
                        ui.colored_label(
                            t.amber,
                            layout["warning"].as_str().unwrap_or("stale_blocked"),
                        );
                    } else {
                        let color = if layout["stale"].as_bool().unwrap_or(false) {
                            t.amber
                        } else if layout["violation_count"].as_u64().unwrap_or(0) > 0 {
                            t.amber
                        } else {
                            t.green
                        };
                        ui.colored_label(
                            color,
                            format!(
                                "排位结果：status={} · towers={} · spans={} · written={} · EPSG:4490 残差 {} mm · violations={}",
                                layout["status"].as_str().unwrap_or("?"),
                                layout["tower_count"],
                                layout["span_count"],
                                layout["written"],
                                layout["writeback_max_residual_mm"],
                                layout["violation_count"]
                            ),
                        );
                        if let Some(skipped) = layout.get("skipped_crossings").and_then(Value::as_array) {
                            if !skipped.is_empty() {
                                ui.label(format!(
                                    "另有 {} 处跨越物 kind 未配置 clearance 规则，未纳入排位校验（保留在断面中）",
                                    skipped.len()
                                ));
                            }
                        }
                    }
                }
            });

            ui.add_space(4.0);
            card(ui, &t, "③ 步骤 7 · 图形化导出平断面图（tl.sheet.export_ui，导出前强制 tl.sheet.validate）", |ui| {
                ui.horizontal(|ui| {
                    ui.label("输出目录:");
                    ui.add(egui::TextEdit::singleline(&mut export_dir).desired_width(260.0));
                    ui.label("文件名:");
                    ui.add(egui::TextEdit::singleline(&mut export_stem).desired_width(100.0));
                });
                ui.horizontal(|ui| {
                    ui.label("格式:");
                    if ui
                        .selectable_label(export_format == "dxf", "DXF（成功导出）")
                        .clicked()
                    {
                        export_format = "dxf".into();
                    }
                    if ui
                        .selectable_label(export_format == "dwg", "DWG（未建模实体明文阻断）")
                        .clicked()
                    {
                        export_format = "dwg".into();
                    }
                    ui.checkbox(&mut overwrite, "覆盖已有文件");
                });
                if ui.button("导出平断面图").clicked() {
                    action = Some(LoopAction::Export);
                }
                if let Some(exported) = &last_export {
                    let ok = exported["exported"].as_bool().unwrap_or(false);
                    let validation = &exported["validation"];
                    if exported["status"].as_str() == Some("error") {
                        ui.colored_label(
                            t.red,
                            format!("上次导出失败：{}", exported["error"].as_str().unwrap_or("")),
                        );
                    } else {
                        let color = if ok { t.green } else { t.red };
                        ui.colored_label(
                            color,
                            format!(
                                "导出结果：exported={} · format={} · bytes={} · validate: layer_ok={} xdata_ok={} · blockers={}",
                                ok,
                                exported["format"].as_str().unwrap_or("?"),
                                exported["bytes"],
                                validation["layer_ok"],
                                validation["xdata_ok"],
                                exported["blocker_count"]
                            ),
                        );
                        if let Some(path) = exported["path"].as_str() {
                            ui.label(format!("已写入：{path}"));
                        }
                        if let Some(blockers) = exported["blockers"].as_array() {
                            for blocker in blockers {
                                ui.colored_label(
                                    t.red,
                                    format!(
                                        "阻断 [{}]{}：{}",
                                        blocker["code"].as_str().unwrap_or("?"),
                                        blocker
                                            .get("handle")
                                            .and_then(Value::as_str)
                                            .map(|h| format!(" handle={h}"))
                                            .unwrap_or_default(),
                                        blocker["detail"].as_str().unwrap_or("")
                                    ),
                                );
                            }
                        }
                    }
                }
            });

            if !message.is_empty() {
                ui.colored_label(t.accent_text, message);
            }
            if !error.is_empty() {
                ui.colored_label(t.red, error);
            }
            ui.label(
                RichText::new(
                    "所有命令只经 process plugin 执行：open-profile / tower-layout / export-ui；stale 断面拒绝错写；DWG 遇未建模实体一律明文阻断且不写残缺文件。",
                )
                .color(t.text_dim)
                .size(11.0),
            );
        });

    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.open_loop = open;
        st.loop_align_id = align_id;
        st.loop_sheet_id = sheet_id;
        st.loop_dem_path = dem_path;
        st.loop_drawing_dir = drawing_dir;
        st.loop_export_dir = export_dir;
        st.loop_export_stem = export_stem;
        st.loop_export_format = export_format;
        st.loop_export_overwrite = overwrite;
        st.loop_backwrite = backwrite;
    });
    if let Some(a) = action {
        apply_loop_action(app, a);
    }
}

/// Patched into the status bar: read-only working/storage mirror capsules.
pub fn status_capsules(app: &mut RustGisApp, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let snap = STATE.with(|s| s.borrow().crs_snapshot.clone());
    let working = snap
        .pointer("/working_crs/projection/epsg")
        .and_then(Value::as_u64)
        .unwrap_or(4548);
    let stale = snap.get("stale_profile_count").and_then(Value::as_u64).unwrap_or(0) > 0
        || snap
            .pointer("/working_crs/calc_crs")
            .and_then(Value::as_u64)
            .is_some_and(|c| c != working);
    let storage = snap.pointer("/storage_crs/epsg").and_then(Value::as_u64).unwrap_or(4490);
    let mut open = false;
    let work_text = format!(
        "工作投影: EPSG:{working}{}",
        if stale { " · Stale 待重算" } else { "" }
    );
    let resp = ui.add(
        egui::Button::new(
            RichText::new(work_text)
                .size(11.0)
                .color(if stale { t.amber } else { t.accent_text }),
        )
        .frame(false),
    );
    if resp
        .on_hover_text("只读快捷镜像：点击打开 TL 菜单栏「工程坐标系」设置")
        .clicked()
    {
        open = true;
    }
    ui.label(
        RichText::new(format!("存储: EPSG:{storage} (只读锁定)"))
            .size(11.0)
            .color(t.text_dim),
    )
    .on_hover_text("可编辑矢量统一以 CGCS2000 地理坐标 EPSG:4490 权威存储；切换工作投影不改写底层数据");
    let (loop_stale, loop_pid) = STATE.with(|s| {
        let st = s.borrow();
        (
            st.loop_status["stale"].as_bool().unwrap_or(false),
            st.loop_status
                .pointer("/active_profile/pid")
                .and_then(Value::as_u64),
        )
    });
    let loop_text = if loop_stale {
        "平断面: Stale 待重算".to_string()
    } else if let Some(pid) = loop_pid {
        format!("平断面: 会话就绪 pid={pid}")
    } else {
        "平断面: 未启动".to_string()
    };
    let mut open_loop = false;
    if ui
        .add(
            egui::Button::new(
                RichText::new(loop_text)
                    .size(11.0)
                    .color(if loop_stale { t.amber } else { t.accent_text }),
            )
            .frame(false),
        )
        .on_hover_text("只读快捷镜像：点击打开 TL 菜单栏「平断面闭环」（步骤 5–7：查看平断面 / 塔位排位 / 导出平断面图）")
        .clicked()
    {
        open_loop = true;
    }
    if open {
        open_crs_settings(app);
    }
    if open_loop {
        open_loop_panel(app);
    }
}

/// Patched into `RustGisApp::ui()` after plugin dialogs.
pub fn show(app: &mut RustGisApp, ctx: &Context) {
    let (open_crs, open_import, open_loop) = STATE.with(|s| {
        let st = s.borrow();
        (st.open_crs, st.open_import, st.open_loop)
    });
    if open_crs {
        show_crs_window(app, ctx);
    }
    if open_import {
        show_import_window(app, ctx);
    }
    if open_loop {
        show_loop_window(app, ctx);
    }
    draw_import_preview(app, ctx);
}

fn card(ui: &mut Ui, t: &Tokens, title: &str, add: impl FnOnce(&mut Ui)) {
    ui.group(|ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).strong().color(t.accent_text));
        ui.add_space(2.0);
        add(ui);
    });
}

fn show_crs_window(app: &mut RustGisApp, ctx: &Context) {
    let (mut open, mut target, mut confirm, mut pause) = STATE.with(|s| {
        let st = s.borrow();
        (
            st.open_crs,
            st.crs_target_epsg.clone(),
            st.crs_confirm_impact,
            st.crs_pause_session,
        )
    });
    let snap = STATE.with(|s| s.borrow().crs_snapshot.clone());
    let candidates = STATE.with(|s| s.borrow().crs_candidates.clone());
    let preflight = STATE.with(|s| s.borrow().crs_preflight.clone());
    let preflight_target = STATE.with(|s| s.borrow().crs_preflight_target.clone());
    let deformation = STATE.with(|s| s.borrow().crs_deformation.clone());
    let message = STATE.with(|s| s.borrow().crs_message.clone());
    let t = Tokens::get(ctx);
    let mut actions: Vec<CrsAction> = Vec::new();

    let storage_epsg = snap
        .pointer("/storage_crs/epsg")
        .and_then(Value::as_u64)
        .unwrap_or(4490);
    let locked_text = format!("CGCS2000 地理坐标（EPSG:{storage_epsg}）");
    let working_epsg = snap
        .pointer("/working_crs/projection/epsg")
        .and_then(Value::as_u64)
        .unwrap_or(4548);
    let options = render_crs_options(&candidates, working_epsg);
    let selected_epsg = parse_epsg_code(&target)
        .filter(|code| options.iter().any(|o| o.epsg == *code))
        .unwrap_or_else(|| {
            options
                .first()
                .map(|o| o.epsg)
                .unwrap_or(DEFAULT_RECOMMENDED_EPSG)
        });
    let selected_text = options
        .iter()
        .find(|o| o.epsg == selected_epsg)
        .map(RenderCrsOption::display)
        .unwrap_or_else(|| format!("EPSG:{selected_epsg}"));
    let recommended = options.first().cloned();

    Window::new("工程坐标系设置")
        .collapsible(false)
        .resizable(true)
        .default_width(640.0)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.label(
                RichText::new("TL 菜单栏 › 工程坐标系 —— 两个下拉框：工程坐标系锁定 CGCS2000 EPSG:4490，渲染坐标系可切换（首项为推荐坐标系）")
                    .color(t.text_dim)
                    .size(12.0),
            );
            ui.add_space(6.0);
            let rev = snap
                .pointer("/working_crs/working_crs_rev")
                .and_then(Value::as_u64)
                .unwrap_or(1);
            let calc = snap
                .pointer("/working_crs/calc_crs")
                .and_then(Value::as_u64)
                .unwrap_or(working_epsg);
            let stale_count = snap
                .get("stale_profile_count")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let profile_count = snap.get("profile_count").and_then(Value::as_u64).unwrap_or(0);

            card(ui, &t, "① 工程坐标系栏（两个下拉框）— 工程坐标系锁定 · 渲染坐标系可切换", |ui| {
                ui.horizontal(|ui| {
                    ui.label("工程坐标系（Storage CRS · 锁定）:");
                    ui.add_enabled_ui(false, |ui| {
                        egui::ComboBox::from_id_salt("tl_storage_crs_locked")
                            .selected_text(locked_text.clone())
                            .width(320.0)
                            .show_ui(ui, |ui| {
                                let _ = ui.selectable_label(
                                    true,
                                    format!("{locked_text} · 只读锁定"),
                                );
                            });
                    })
                    .response
                    .on_disabled_hover_text(
                        "Layer 1 权威存储固定 CGCS2000 地理坐标 EPSG:4490，不允许在此修改；切换渲染坐标系不改写底层数据",
                    );
                    ui.label(RichText::new("只读锁定").color(t.text_dim).size(11.0));
                });
                ui.horizontal(|ui| {
                    ui.label("渲染坐标系（Working CRS）:");
                    let mut chosen = selected_epsg;
                    egui::ComboBox::from_id_salt("tl_render_crs")
                        .selected_text(selected_text.clone())
                        .width(440.0)
                        .show_ui(ui, |ui| {
                            for opt in &options {
                                ui.selectable_value(&mut chosen, opt.epsg, opt.display());
                            }
                        });
                    if chosen != selected_epsg {
                        target = format!("EPSG:{chosen}");
                        actions.push(CrsAction::Preflight(target.clone()));
                        actions.push(CrsAction::Deformation(target.clone()));
                    }
                });
                if let Some(rec) = &recommended {
                    if !rec.reason.is_empty() {
                        ui.colored_label(t.green, format!("推荐首项：{}", rec.reason));
                    }
                }
                ui.label(format!(
                    "当前：EPSG:{working_epsg} · working_crs_rev={rev} · calc_crs=EPSG:{calc}{}",
                    if calc != working_epsg { "（Stale 待重算）" } else { "（已追平）" }
                ));
                if let Some(d) = &deformation {
                    ui.label(format!(
                        "长度变形体检：约 {} mm/km · {}（绿 ≤25 / 黄 ≤100 / 红 >100）",
                        d.get("max_deformation_mm_per_km").and_then(Value::as_i64).unwrap_or(-1),
                        d.get("tier").and_then(Value::as_str).unwrap_or("?")
                    ));
                }
                ui.horizontal(|ui| {
                    let pf_display = preflight
                        .as_ref()
                        .and_then(|p| p.get("display_level"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let pf_allowed = preflight
                        .as_ref()
                        .and_then(|p| p.get("allowed"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let pf_level = preflight
                        .as_ref()
                        .and_then(|p| p.get("level"))
                        .and_then(Value::as_str)
                        .unwrap_or("level_0");
                    let pf_matches = parse_epsg_code(&preflight_target)
                        == parse_epsg_code(&target);
                    let need_confirm = pf_level == "level_1";
                    let can_apply = preflight.is_some()
                        && pf_matches
                        && pf_allowed
                        && pf_display != "L2"
                        && pf_display != "L3"
                        && (!need_confirm || confirm);
                    let apply = ui
                        .add_enabled(can_apply, egui::Button::new("应用渲染坐标系"))
                        .on_disabled_hover_text(
                            "切换渲染坐标系后自动预检；L2/L3 强阻断必须处理后方可切换，Level 1 需勾选影响确认",
                        );
                    if apply.clicked() {
                        actions.push(CrsAction::Apply(target.clone()));
                    }
                });
                if let Some(p) = &preflight {
                    let level = p.get("display_level").and_then(Value::as_str).unwrap_or("?");
                    let hint = p.get("hint").and_then(Value::as_str).unwrap_or("");
                    ui.colored_label(level_color(&t, level), format!("{level} · {hint}"));
                    if let Some(blockers) = p.get("blockers").and_then(Value::as_array) {
                        if !blockers.is_empty() {
                            let names: Vec<&str> = blockers
                                .iter()
                                .filter_map(Value::as_str)
                                .collect();
                            ui.colored_label(t.red, format!("阻断项：{}", names.join(", ")));
                        }
                    }
                    let lvl = p.get("level").and_then(Value::as_str).unwrap_or("level_0");
                    if lvl == "level_1" {
                        ui.checkbox(
                            &mut confirm,
                            "已阅读影响清单：EPSG:4490 真值不改写；视口/OTF 缓存自动刷新；旧断面标为待重算",
                        );
                    }
                    if p.get("display_level").and_then(Value::as_str) == Some("L2") {
                        ui.checkbox(&mut pause, "已暂停联动会话并处理未裁决冲突（L2 保护门禁）");
                        ui.label(
                            RichText::new("L2 强阻断：请先暂停会话、提交草图或处理冲突后再切换。")
                                .color(t.red)
                                .size(12.0),
                        );
                    }
                    if p.get("display_level").and_then(Value::as_str) == Some("L3") {
                        ui.label(
                            RichText::new("L3 强制拒绝：EPSG:3857 / 纯地理坐标系 / 缺基准参数禁止作为渲染坐标系。")
                                .color(t.red)
                                .size(12.0),
                        );
                    }
                }
                if stale_count > 0 || profile_count > 0 {
                    ui.horizontal(|ui| {
                        ui.label(format!("断面：已提取 {profile_count} 批，待重算 {stale_count} 批"));
                        if ui.button("标记已按当前投影重算").clicked() {
                            actions.push(CrsAction::MarkRecomputed);
                        }
                    });
                }
            });

            ui.add_space(4.0);
            card(ui, &t, "② 权威存储（Storage CRS）— 工程级锁定 · 切换工作投影不改写", |ui| {
                ui.label("EPSG:4490 / CGCS2000 地理坐标（Layer 1 权威存储，只读锁定）");
                let writes = snap
                    .pointer("/cache/storage_layer_writes")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                ui.colored_label(
                    t.green,
                    format!("底层可编辑矢量统一 EPSG:4490；storage_layer_writes={writes}，切换投影零磁盘写"),
                );
            });

            ui.add_space(4.0);
            card(ui, &t, "③ CAD 局部与平断面图面（CAD Local / Sheet CRS）— 由工作投影派生", |ui| {
                let origin_e = snap.pointer("/cad_local/origin_e_mm").and_then(Value::as_i64).unwrap_or(520_000_000);
                let origin_n = snap.pointer("/cad_local/origin_n_mm").and_then(Value::as_i64).unwrap_or(3_400_000_000);
                let rot = snap.pointer("/cad_local/rotation_cdeg").and_then(Value::as_i64).unwrap_or(0);
                let scale = snap.pointer("/cad_local/scale_ppm").and_then(Value::as_i64).unwrap_or(1_000_000);
                ui.label("平断面主模式：线性参考（station_mm / elev_mm，图面毫米）");
                ui.label(format!(
                    "平面二级模式（TL-3）：局部原点 E={:.3} m, N={:.3} m, rotation={:.2}°, scale={:.6}",
                    origin_e as f64 / 1000.0,
                    origin_n as f64 / 1000.0,
                    rot as f64 / 100.0,
                    scale as f64 / 1_000_000.0
                ));
                let vector_rev = snap.pointer("/cache/vector_otf_rev").and_then(Value::as_u64).unwrap_or(1);
                let index_rev = snap.pointer("/cache/spatial_index_rev").and_then(Value::as_u64).unwrap_or(1);
                let raster_rev = snap.pointer("/cache/raster_otf_rev").and_then(Value::as_u64).unwrap_or(1);
                let profile_rev = snap.pointer("/cache/profile_corridor_rev").and_then(Value::as_u64).unwrap_or(1);
                let pending = snap.pointer("/cache/raster_refresh_pending").and_then(Value::as_bool).unwrap_or(false);
                ui.label(format!(
                    "缓存：矢量OTF rev={vector_rev} · 空间索引 rev={index_rev} · DOM/DEM 瓦片 rev={raster_rev}{} · 断面/走廊 rev={profile_rev}（stale 只读保留）",
                    if pending { "（异步刷新中）" } else { "" }
                ));
            });

            ui.add_space(6.0);
            if !message.is_empty() {
                ui.colored_label(t.accent_text, message);
            }
            ui.label(
                RichText::new("硬拒绝：EPSG:3857（Web Mercator）与地理坐标系禁止作为渲染坐标系；选择后自动预检 L0–L3，切换只刷新缓存，绝不改写 EPSG:4490 真值。")
                    .color(t.text_dim)
                    .size(11.0),
            );
        });

    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.open_crs = open;
        st.crs_target_epsg = target;
        st.crs_confirm_impact = confirm;
        st.crs_pause_session = pause;
    });
    for a in actions {
        apply_crs_action(app, a);
    }
}

fn show_import_window(app: &mut RustGisApp, ctx: &Context) {
    let (mut open, mut path, mut source_epsg, mut commit_track, mut target_layer, mut confirmed, mut null_ack, mut extent_ack) =
        STATE.with(|s| {
            let st = s.borrow();
            (
                st.open_import,
                st.import_path.clone(),
                st.import_source_epsg.clone(),
                st.import_commit_track.clone(),
                st.import_target_layer.clone(),
                st.import_user_confirmed,
                st.import_null_ack,
                st.import_extent_ack,
            )
        });
    let kind = STATE.with(|s| s.borrow().import_kind);
    let inspect = STATE.with(|s| s.borrow().import_inspect.clone());
    let preview = STATE.with(|s| s.borrow().import_preview.clone());
    let preview_ref = preview.as_ref().cloned().unwrap_or(Value::Null);
    let measured = STATE
        .with(|s| s.borrow().import_measured.clone())
        .unwrap_or(Value::Null);
    let committed = STATE.with(|s| s.borrow().import_commit.clone());
    let error = STATE.with(|s| s.borrow().import_error.clone());
    let t = Tokens::get(ctx);
    let mut action: Option<ImportAction> = None;

    Window::new(kind.title())
        .collapsible(false)
        .resizable(true)
        .default_width(620.0)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("文件路径:");
                ui.add(egui::TextEdit::singleline(&mut path).desired_width(360.0));
                if ui.button("检查 (Inspect)").clicked() {
                    action = Some(ImportAction::Inspect);
                }
            });
            ui.label(
                RichText::new("原始文件只读不改写；缺失 CRS 严禁静默按 WGS84 或工程投影处理。")
                    .color(t.text_dim)
                    .size(11.0),
            );
            if kind != ImportKind::Remote {
                ui.horizontal(|ui| {
                    ui.label("目标预制图层（可选）:");
                    ui.add(egui::TextEdit::singleline(&mut target_layer).desired_width(180.0));
                });
            }
            ui.separator();
            if let Some(inspect) = &inspect {
                let track = inspect.get("track").and_then(Value::as_str).unwrap_or("?");
                let track_c = track == "track_c";
                let confidence = inspect
                    .pointer("/source/confidence")
                    .and_then(Value::as_str)
                    .unwrap_or("?");
                let source_epsg_value = inspect
                    .pointer("/source/epsg")
                    .and_then(Value::as_u64)
                    .map(|v| format!("EPSG:{v}"))
                    .unwrap_or_else(|| "（来源缺失/自定义 WKT）".into());
                let feature_count = inspect.get("feature_count").and_then(Value::as_u64).unwrap_or(0);
                let commit_allowed = inspect.get("commit_allowed").and_then(Value::as_bool).unwrap_or(false);
                if track_c {
                    ui.colored_label(
                        t.red,
                        "轨道 C · 缺失 CRS 硬拦截：未检测到可用坐标系定义，禁止静默放行（不按 WGS84/工程投影兜底）",
                    );
                } else if track == "track_b" {
                    ui.colored_label(t.green, "轨道 B · 只读引用 / 视口 OTF：保留原生 source_crs，不重投影落盘");
                } else {
                    ui.colored_label(t.green, "轨道 A · 归一化入库：复制为 EPSG:4490 并分配 tl_uuid，原始文件只读不改");
                }
                ui.label(format!(
                    "track={track} · confidence={confidence} · source_crs={source_epsg_value} · feature_count={feature_count}"
                ));
                if let Some(extent) = inspect.get("extent") {
                    if !extent.is_null() {
                        ui.label(format!(
                            "源范围：x {}..{}, y {}..{} ({})",
                            extent.get("min_x").and_then(Value::as_f64).unwrap_or(0.0),
                            extent.get("max_x").and_then(Value::as_f64).unwrap_or(0.0),
                            extent.get("min_y").and_then(Value::as_f64).unwrap_or(0.0),
                            extent.get("max_y").and_then(Value::as_f64).unwrap_or(0.0),
                            extent.get("unit").and_then(Value::as_str).unwrap_or("?")
                        ));
                    }
                }
                if let Some(points) = inspect.get("sample_points").and_then(Value::as_array) {
                    if !points.is_empty() {
                        let text: Vec<String> = points
                            .iter()
                            .filter_map(|p| {
                                Some(format!(
                                    "({:.6}, {:.6})",
                                    p.get("x").and_then(Value::as_f64)?,
                                    p.get("y").and_then(Value::as_f64)?
                                ))
                            })
                            .collect();
                        ui.label(format!("样本坐标：{}", text.join("  ")));
                    }
                }
                if let Some(issues) = inspect.get("issues").and_then(Value::as_array) {
                    for issue in issues {
                        let code = issue.get("code").and_then(Value::as_str).unwrap_or("?");
                        let detail = issue.get("detail").and_then(Value::as_str).unwrap_or("");
                        let severity = issue
                            .get("severity")
                            .and_then(Value::as_str)
                            .unwrap_or_else(|| issue_severity(code));
                        let color = match severity {
                            "block" => t.red,
                            "strong_confirm" => t.amber,
                            _ => t.text_dim,
                        };
                        ui.colored_label(color, format!("[{severity}] {code}: {detail}"));
                    }
                }

                if track_c {
                    ui.separator();
                    ui.label(RichText::new("缺失 CRS 引导：选择源坐标系 → 叠加预览（红框）→ 显式确认").strong());
                    if let Some(candidates) = inspect.get("suggested_candidates").and_then(Value::as_array) {
                        if !candidates.is_empty() {
                            ui.horizontal_wrapped(|ui| {
                                ui.label("启发式候选（不自动生效）:");
                                for c in candidates {
                                    if let Some(code) = c.as_u64() {
                                        if ui.button(format!("EPSG:{code}")).clicked() {
                                            source_epsg = format!("EPSG:{code}");
                                        }
                                    }
                                }
                            });
                        }
                    }
                    ui.horizontal(|ui| {
                        ui.label("源坐标系 EPSG:");
                        ui.add(egui::TextEdit::singleline(&mut source_epsg).desired_width(120.0));
                        if ui.button("叠加预览（红框）").clicked() {
                            action = Some(ImportAction::Preview(source_epsg.clone()));
                        }
                    });
                    if let Some(p) = &preview {
                        let ext = p.get("lonlat_extent").and_then(Value::as_array).cloned().unwrap_or_default();
                        let lon_min = ext.first().and_then(Value::as_f64).unwrap_or(0.0);
                        let lat_min = ext.get(1).and_then(Value::as_f64).unwrap_or(0.0);
                        let lon_max = ext.get(2).and_then(Value::as_f64).unwrap_or(0.0);
                        let lat_max = ext.get(3).and_then(Value::as_f64).unwrap_or(0.0);
                        let center = p.get("data_center_lonlat").and_then(Value::as_array);
                        let center_text = center
                            .map(|c| {
                                format!(
                                    "，中心 ({:.6}°E, {:.6}°N)",
                                    c.first().and_then(Value::as_f64).unwrap_or((lon_min + lon_max) * 0.5),
                                    c.get(1).and_then(Value::as_f64).unwrap_or((lat_min + lat_max) * 0.5)
                                )
                            })
                            .unwrap_or_default();
                        if preview_valid(p) && preview_requires_strong_confirm(p) {
                            let issue = p.get("issue").cloned().unwrap_or(Value::Null);
                            ui.colored_label(
                                t.amber,
                                format!(
                                    "强确认提醒（可勾选确认后继续）：{} {} · 经纬度范围 [{:.4}, {:.4}] .. [{:.4}, {:.4}]{center_text}",
                                    issue.get("code").and_then(Value::as_str).unwrap_or("EXTENT_ANOMALY_WARN"),
                                    issue.get("detail").and_then(Value::as_str).unwrap_or(""),
                                    lon_min,
                                    lat_min,
                                    lon_max,
                                    lat_max
                                ),
                            );
                        } else if preview_valid(p) {
                            ui.colored_label(
                                t.green,
                                format!(
                                    "预览有效：地图红框标出落位，经纬度范围 [{:.4}, {:.4}] .. [{:.4}, {:.4}]{center_text}",
                                    lon_min, lat_min, lon_max, lat_max
                                ),
                            );
                        } else {
                            let issue = p.get("issue").cloned().unwrap_or(Value::Null);
                            ui.colored_label(
                                t.red,
                                format!(
                                    "预览拦截：{} {}",
                                    issue.get("code").and_then(Value::as_str).unwrap_or("CRS_MISSING"),
                                    issue.get("detail").and_then(Value::as_str).unwrap_or("")
                                ),
                            );
                        }
                    }
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(commit_track == "track_a", "作为轨道 A 归一化入库")
                            .clicked()
                        {
                            commit_track = "track_a".into();
                        }
                        if ui
                            .selectable_label(commit_track == "track_b", "作为轨道 B 只读引用")
                            .clicked()
                        {
                            commit_track = "track_b".into();
                        }
                    });
                }

                ui.separator();
                let source_datum = if track_c {
                    source_from_epsg_text(&source_epsg)
                        .ok()
                        .and_then(|s| s.get("datum").and_then(Value::as_str).map(str::to_string))
                        .unwrap_or_else(|| "other".into())
                } else {
                    inspect
                        .pointer("/source/datum")
                        .and_then(Value::as_str)
                        .unwrap_or("other")
                        .to_string()
                };
                if source_datum == "wgs84" {
                    ui.label("WGS84 → CGCS2000：同椭球静态微差披露（null_static_approx），非静默零偏。");
                }
                if source_datum != "cgcs2000" && source_datum != "wgs84" {
                    ui.checkbox(
                        &mut null_ack,
                        format!(
                            "该基准（{source_datum}）缺 7 参/3 参/格网参数；我已知情确认零偏近似偏差"
                        ),
                    );
                }
                if needs_extent_ack(&inspect, &preview_ref) {
                    ui.checkbox(
                        &mut extent_ack,
                        "落位距当前工程超过 50 km（EXTENT_ANOMALY_WARN），我已核对 3° 带号与经纬度中心并确认继续",
                    );
                }
                if !measured.is_null() {
                    ui.label(format!(
                        "往返残差实测：plane={} mm, geographic={} nanodeg (门禁 ≤1.0 mm / ≤10 nanodeg)",
                        measured.get("max_plane_roundtrip_mm").and_then(Value::as_i64).unwrap_or(-1),
                        measured.get("max_geographic_roundtrip_nanodegrees").and_then(Value::as_i64).unwrap_or(-1)
                    ));
                }
                ui.checkbox(
                    &mut confirmed,
                    if track_c {
                        "我已核对红框落位与经纬度中心，按所选 source_crs 执行导入（原始文件不动）"
                    } else if track == "track_b" {
                        "确认按只读引用加载（保留 source_crs，视口 OTF / DEM 反向采样；原文件不改写）"
                    } else {
                        "确认归一化入库（复制为 EPSG:4490 + 分配 tl_uuid；原始文件只读不改写）"
                    },
                );
                let preview_ok = preview_valid(&preview_ref);
                let commit_track_c = if track_c {
                    Some(commit_track.as_str())
                } else {
                    Some(track)
                };
                let residual_ok = commit_track_c != Some("track_a")
                    || !measured.is_null()
                    || preview_ref
                        .get("residual")
                        .is_some_and(|r| !r.is_null());
                let source_ok = !(track_c && source_from_epsg_text(&source_epsg).is_err());
                let datum_ack_ok = source_datum == "cgcs2000" || source_datum == "wgs84" || null_ack;
                let extent_ack_needed = needs_extent_ack(&inspect, &preview_ref);
                let can_commit = commit_button_allowed(
                    track_c,
                    confirmed,
                    preview_ok,
                    commit_allowed,
                    residual_ok,
                    source_ok,
                    datum_ack_ok,
                    extent_ack_needed,
                    extent_ack,
                );
                let commit = ui
                    .add_enabled(can_commit, egui::Button::new("确认提交导入"))
                    .on_disabled_hover_text(
                        "需先勾选确认；轨道 C 需预览无阻断，强确认项需勾选；轨道 A 需有实测往返残差；阻断项未解决不得提交",
                    );
                if commit.clicked() {
                    action = Some(ImportAction::Commit);
                }
            } else {
                ui.label("填写文件路径后点击「检查 (Inspect)」开始只读校验。");
            }
            if let Some(commit) = &committed {
                ui.separator();
                ui.colored_label(t.green, "导入提交成功");
                for key in [
                    "import_mode",
                    "feature_count",
                    "original_file_unchanged",
                    "source_sha256_before",
                    "source_sha256_after",
                    "store_path",
                ] {
                    if let Some(v) = commit.get(key) {
                        ui.label(format!("{key}: {v}"));
                    }
                }
                if let Some(u) = commit.get("assigned_uuids").and_then(Value::as_array) {
                    ui.label(format!("assigned_uuids: {} 个", u.len()));
                }
                if let Some(r) = commit.get("residual").filter(|r| !r.is_null()) {
                    ui.label(format!("实测残差: {r}"));
                }
            }
            if !error.is_empty() {
                ui.colored_label(t.red, error);
            }
        });

    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.open_import = open;
        st.import_path = path;
        st.import_source_epsg = source_epsg;
        st.import_commit_track = commit_track;
        st.import_target_layer = target_layer;
        st.import_user_confirmed = confirmed;
        st.import_null_ack = null_ack;
        st.import_extent_ack = extent_ack;
    });
    if let Some(a) = action {
        apply_import_action(app, a);
    }
}

fn draw_import_preview(app: &RustGisApp, ctx: &Context) {
    let (open, preview) = STATE.with(|s| {
        let st = s.borrow();
        (st.open_import, st.import_preview.clone())
    });
    if !open {
        return;
    }
    let Some(preview) = preview else { return };
    let Some(rect) = MAP_RECT.with(|r| r.get()) else {
        return;
    };
    let valid = preview.get("valid").and_then(Value::as_bool).unwrap_or(false);
    let corners = preview
        .get("corners")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let map = app.session.map();
    let w = rect.width() as f64;
    let h = rect.height() as f64;
    if w <= 1.0 || h <= 1.0 {
        return;
    }
    let mut pts: Vec<Pos2> = Vec::new();
    for corner in &corners {
        let Some(arr) = corner.as_array() else { continue };
        let (Some(lon), Some(lat)) = (arr.first().and_then(Value::as_f64), arr.get(1).and_then(Value::as_f64)) else {
            continue;
        };
        let Some(m) = map.to_map(Coord::new(lon, lat)) else { continue };
        let Some((sx, sy)) = map.camera.try_to_screen(m, w, h) else { continue };
        if !sx.is_finite() || !sy.is_finite() {
            continue;
        }
        pts.push(pos2(rect.min.x + sx as f32, rect.min.y + sy as f32));
    }
    let red = Color32::from_rgb(0xD1, 0x3C, 0x3C);
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        Id::unique("tl_crs_import_preview"),
    ));
    if valid && pts.len() == 4 {
        let closed = vec![pts[0], pts[1], pts[2], pts[3], pts[0]];
        painter.extend(egui::Shape::dashed_line(
            &closed,
            Stroke::new(2.0, red),
            6.0,
            4.0,
        ));
        let label = if preview_requires_strong_confirm(&preview) {
            format!(
                "轨道 C 预览（强确认 {}）：按所选源坐标系落位，请核对带号",
                preview_issue_code(&preview).unwrap_or("EXTENT_ANOMALY_WARN")
            )
        } else {
            "轨道 C 预览：按所选源坐标系落位".to_string()
        };
        painter.text(
            pos2(pts[0].x.min(pts[2].x) + 4.0, pts[0].y.min(pts[2].y) - 18.0),
            Align2::LEFT_TOP,
            label,
            FontId::proportional(13.0),
            red,
        );
    } else if !valid {
        painter.rect_stroke(
            rect.shrink(2.0),
            CornerRadius::same(3),
            Stroke::new(3.0, red),
            egui::StrokeKind::Inside,
        );
        let msg = preview
            .get("issue")
            .and_then(|i| i.get("code"))
            .and_then(Value::as_str)
            .unwrap_or("CRS_MISSING");
        painter.text(
            pos2(rect.min.x + 16.0, rect.min.y + 16.0),
            Align2::LEFT_TOP,
            format!("轨道 C 红框拦截：缺失/无效 CRS（{msg}），禁止静默放行"),
            FontId::proportional(15.0),
            red,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::{NodeT, Queryable};

    fn harness() -> egui_kittest::Harness<'static, RustGisApp> {
        egui_kittest::Harness::builder()
            .with_size(egui::vec2(1400.0, 860.0))
            .with_max_steps(64)
            .build_ui_state(
                |ui, app: &mut RustGisApp| {
                    let ctx = ui.ctx().clone();
                    app.logic(&ctx);
                    app.ui(ui);
                },
                RustGisApp::with_sample(),
            )
    }

    #[test]
    fn coordinate_system_settings_open_from_the_tl_ribbon_command() {
        let mut h = harness();
        h.run();
        h.state_mut()
            .run_by_user("plugin:tl-cad-sync/crs-settings", Value::Null)
            .unwrap();
        h.run_steps(3);
        assert!(STATE.with(|s| s.borrow().open_crs));
        h.get_by_label("工程坐标系设置");
        let locked = h.get_by_value("CGCS2000 地理坐标（EPSG:4490）");
        assert!(
            locked.accesskit_node().is_disabled(),
            "engineering/storage CRS dropdown is locked"
        );
        h.get_by_value("推荐 · CGCS2000 / 3-degree GK CM 117E (EPSG:4548)");
        h.get_by_label("应用渲染坐标系");
        assert!(
            h.query_all_by_label("按主路径自动推带").next().is_none(),
            "old auto-recommend button is no longer the primary interaction"
        );
        assert!(
            h.query_all_by_label("目标 EPSG:").next().is_none(),
            "manual EPSG text input is removed from the coordinate-system bar"
        );
        // A forbidden EPSG:3857 preflight/apply is not reachable as Level 0/1.
        assert!(target_spec("EPSG:3857").is_ok());
        assert!(target_spec("EPSG:4548").is_ok());
        assert!(target_spec("not-a-code").is_err());
    }

    #[test]
    fn render_crs_dropdown_lists_recommended_first_and_switches_target() {
        let candidates = json!({
            "recommended_epsg": 4549,
            "options": [
                {"epsg": 4549, "label": "CGCS2000 / 3-degree GK CM 120E", "recommended": true, "reason": "按主路径中心经度推荐 CM 120°E (EPSG:4549)"},
                {"epsg": 4548, "label": "CGCS2000 / 3-degree GK CM 117E", "recommended": false},
                {"epsg": 3857, "label": "Web Mercator", "recommended": false},
                {"epsg": 4490, "label": "CGCS2000 geographic", "recommended": false},
                {"epsg": 4326, "label": "WGS84 geographic", "recommended": false}
            ]
        });
        let opts = render_crs_options(&candidates, 4548);
        assert_eq!(opts[0].epsg, 4549);
        assert!(opts[0].recommended);
        assert!(opts[0].display().starts_with("推荐 · "));
        assert!(opts
            .iter()
            .all(|o| o.epsg != 3857 && o.epsg != 4490 && o.epsg != 4326));

        let mut h = harness();
        h.run();
        h.state_mut()
            .run_by_user("plugin:tl-cad-sync/crs-settings", Value::Null)
            .unwrap();
        h.run_steps(2);
        STATE.with(|s| {
            let mut st = s.borrow_mut();
            st.crs_candidates = candidates.clone();
            st.crs_target_epsg = "EPSG:4549".into();
        });
        h.run_steps(2);
        h.get_by_value("推荐 · CGCS2000 / 3-degree GK CM 120E (EPSG:4549)")
            .click();
        h.run_steps(2);
        h.get_by_label("CGCS2000 / 3-degree GK CM 117E (EPSG:4548)")
            .click();
        h.run_steps(2);
        assert_eq!(
            STATE.with(|s| s.borrow().crs_target_epsg.clone()),
            "EPSG:4548"
        );
        assert!(STATE.with(|s| s.borrow().crs_target_epsg != "EPSG:4490"));
        // Locked storage combo never offers a switchable option.
        let locked = h.get_by_value("CGCS2000 地理坐标（EPSG:4490）");
        assert!(locked.accesskit_node().is_disabled());
    }

    #[test]
    fn import_wizard_window_and_red_preview_frame_render() {
        let mut h = harness();
        h.run();
        h.state_mut()
            .run_by_user("plugin:tl-cad-sync/import-remote", Value::Null)
            .unwrap();
        h.run_steps(2);
        assert!(STATE.with(|s| s.borrow().open_import));
        h.get_by_label("导入遥感 / DEM（轨道 B 只读引用）");
        h.get_by_label("检查 (Inspect)");
        // Valid candidate overlay geometry draws a dashed red frame; invalid
        // candidate draws the red map border. Neither may panic or drop frames.
        STATE.with(|s| {
            let mut st = s.borrow_mut();
            st.import_preview = Some(json!({
                "valid": true,
                "corners": [[116.0, 30.0], [117.0, 30.0], [117.0, 31.0], [116.0, 31.0]],
                "lonlat_extent": [116.0, 30.0, 117.0, 31.0],
                "issue": null
            }));
        });
        h.run_steps(2);
        STATE.with(|s| {
            let mut st = s.borrow_mut();
            st.import_preview = Some(json!({
                "valid": false,
                "corners": [],
                "issue": {"code": "CRS_MISSING", "detail": "missing"}
            }));
        });
        h.run_steps(2);
        assert!(MAP_RECT.with(|r| r.get()).is_some(), "map rect sampled for the overlay");
    }

    #[test]
    fn profile_loop_window_opens_from_tl_ribbon_and_shows_step57_entries() {
        let mut h = harness();
        h.run();
        h.state_mut()
            .run_by_user("plugin:tl-cad-sync/open-profile", Value::Null)
            .unwrap();
        h.run_steps(3);
        assert!(STATE.with(|s| s.borrow().open_loop));
        h.get_by_label("平断面闭环（步骤 5–7）");
        h.get_by_label("一键查看平断面（LineaCAD）");
        h.get_by_label("一键 tower-layout 排位");
        h.get_by_label("导出平断面图");

        // Stale readback renders the explicit calc_crs != working_crs warning.
        STATE.with(|s| {
            s.borrow_mut().loop_status = json!({
                "stale": true,
                "writeback_allowed": false,
                "writeback_blocked": true,
                "stale_warning": "stale profile: calc_crs EPSG:4548 != working EPSG:4549 (working_crs_rev 2); tower write-back refused until recomputed",
                "working_crs": 4549,
                "working_crs_rev": 2,
                "calc_crs": 4548,
                "active_profile": null,
                "last_open_profile": null,
                "last_tower_layout": null,
                "last_export_ui": null
            });
        });
        h.run_steps(2);
        h.get_by_label("stale profile: calc_crs EPSG:4548 != working EPSG:4549 (working_crs_rev 2); tower write-back refused until recomputed");
    }

    #[test]
    fn strong_confirm_preview_is_confirmable_while_blocks_stay_refused() {
        let warning = json!({
            "valid": true,
            "requires_confirmation": true,
            "issue": {
                "code": "EXTENT_ANOMALY_WARN",
                "severity": "strong_confirm",
                "detail": "数据落位中心距当前工程中心约 120.4 km"
            },
            "corners": [[117.0, 30.7], [117.01, 30.7], [117.01, 30.71], [117.0, 30.71]]
        });
        assert!(preview_valid(&warning));
        assert!(preview_requires_strong_confirm(&warning));
        assert!(needs_extent_ack(&json!({}), &warning));
        // Confirmed without the strong-confirm acknowledgement is still refused.
        assert!(!commit_button_allowed(
            true, true, true, true, true, true, true, true, false
        ));
        // Once both explicit confirmations are checked, track C can commit.
        assert!(commit_button_allowed(
            true, true, true, true, true, true, true, true, true
        ));
        // Unconfirmed is refused even when the preview is clean.
        assert!(!commit_button_allowed(
            true, false, true, true, true, true, true, false, false
        ));

        // Real blocking issues keep `valid=false` and cannot be bypassed.
        let blocked = json!({
            "valid": false,
            "requires_confirmation": false,
            "issue": {
                "code": "CRS_RANGE_MISMATCH",
                "severity": "block",
                "detail": "坐标范围与所选 CRS 不匹配"
            },
            "corners": []
        });
        assert!(!preview_valid(&blocked));
        assert!(!preview_requires_strong_confirm(&blocked));
        assert!(!commit_button_allowed(
            true, true, false, true, true, true, true, false, true
        ));

        // Track A/B still gate on `commit_allowed`, not on the track-C preview.
        assert!(commit_button_allowed(
            false, true, false, true, true, true, true, false, false
        ));
        assert!(!commit_button_allowed(
            false, true, true, false, true, true, true, false, false
        ));
    }
}
