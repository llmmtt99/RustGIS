//! Branding: built-in plugin project template takeover (TL-65 / Stage 2).
//!
//! A loaded process plugin (id from `brand.toml`'s `builtin_plugin_id`) may ship
//! `templates/tl-demo.rgistemplate`, generated from the same `categories.toml` the
//! bridge uses. This module turns that canonical template into the GUI's new
//! project and the default sample project:
//!
//! - `from_template` reads the plugin's template as-is (empty features, `EPSG:4548`,
//!   all groups, prefab layers and field schemas).
//! - `sample` uses the same template and overlays the demo seed's features
//!   (`templates/gis-seed.json`), routing each feature to the template layer whose
//!   `categories.toml` `source_layer` matches its `tl:category` (unregistered
//!   categories go to `TL-DEFAULT`; features whose geometry doesn't fit the layer
//!   are left out rather than mutating the schema).
//!
//! No schema is duplicated here: the template, categories and seed are read from
//! the plugin's own `templates/` folder at run time. When no template is available
//! callers fall back to the upstream blank/World Atlas behaviour.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::data::{FieldType, Geometry, Value as Attr};
use crate::geom::Coord;
use crate::{Project, Session};

const TEMPLATE_FILE: &str = "tl-demo.rgistemplate";
const CATEGORIES_FILE: &str = "categories.toml";
const SEED_FILE: &str = "gis-seed.json";
const DEFAULT_LAYER: &str = "TL-DEFAULT";

/// The loaded built-in plugin's templates folder, when it ships the files the caller needs.
///
/// `Ok(None)` means no plugin with the built-in id is loaded at all (upstream's own behaviour,
/// used by tests without a plugin). Once a plugin with that id is loaded, a disabled plugin, a
/// plugin without a folder (a `.rgplugin` unpacked copy keeps its own folder), or a folder whose
/// `templates/` is missing required files is an explicit error naming the plugin's source and
/// folder, so a user override without templates is diagnosable instead of silently falling back
/// to World Atlas or an empty project.
#[cfg(not(target_arch = "wasm32"))]
fn template_dir(sample: bool) -> Result<Option<PathBuf>, String> {
    let Some(plugin) = crate::plugins::get(crate::BUILTIN_PLUGIN_ID) else {
        return Ok(None);
    };
    let source = plugin.source.as_str();
    if !plugin.enabled {
        return Err(format!(
            "plugin '{}' loaded from {source} is disabled, so its project template can't be used",
            plugin.manifest.id
        ));
    }
    let Some(dir) = plugin.dir() else {
        return Err(format!(
            "plugin '{}' loaded from {source} has no plugin folder, so its templates/ can't be read",
            plugin.manifest.id
        ));
    };
    let templates = dir.join("templates");
    let required: &[&str] = if sample {
        &[TEMPLATE_FILE, SEED_FILE, CATEGORIES_FILE]
    } else {
        &[TEMPLATE_FILE]
    };
    let missing: Vec<String> = required
        .iter()
        .filter(|name| !templates.join(name).is_file())
        .map(|name| format!("templates/{name}"))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "plugin '{}' loaded from {source} (folder {}) is missing {}",
            plugin.manifest.id,
            dir.display(),
            missing.join(", ")
        ));
    }
    Ok(Some(templates))
}

#[cfg(target_arch = "wasm32")]
fn template_dir(_sample: bool) -> Result<Option<PathBuf>, String> {
    Ok(None)
}

/// Builds a new project from the built-in plugin template; `Ok(None)` when no loaded
/// plugin provides one (the caller falls back to the upstream empty project).
pub(crate) fn from_template(s: &Session, name: &str, params: &Value) -> Result<Option<(Project, crate::received::Named)>, String> {
    let Some(dir) = template_dir(false)? else {
        return Ok(None);
    };
    let text = read_template(&dir)?;
    let lead = "the built-in project template";
    let (mut project, named) = read_project(s, &text, params, lead)?;
    project.name = name.to_string();
    Ok(Some((project, named)))
}

/// Builds the default sample project from the built-in template plus the plugin's
/// demo seed features; `Ok(None)` when no loaded plugin provides a template.
pub(crate) fn sample(s: &Session, name: &str, params: &Value) -> Result<Option<(Project, crate::received::Named)>, String> {
    let Some(dir) = template_dir(true)? else {
        return Ok(None);
    };
    let text = read_template(&dir)?;
    let lead = "the built-in sample project";
    let (mut project, named) = read_project(s, &text, params, lead)?;
    project.name = name.to_string();
    attach_demo_features(&mut project, &dir)?;
    Ok(Some((project, named)))
}

fn read_template(dir: &Path) -> Result<String, String> {
    let path = dir.join(TEMPLATE_FILE);
    fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
}

fn read_project(s: &Session, text: &str, params: &Value, what: &str) -> Result<(Project, crate::received::Named), String> {
    let reach = s.file_reach(params);
    let (project, named) =
        Project::from_import_json_within(text, None, reach, crate::cmd::project::defer_point_clouds(s)).map_err(|e| {
            format!("{what}: {}", e.replace("MappaGIS project", "MappaGIS template").replace("this project ", "this template "))
        })?;
    Ok((project, named))
}

/// Overlays the demo seed's features onto the matching template layers.
fn attach_demo_features(project: &mut Project, dir: &Path) -> Result<(), String> {
    let seed_path = dir.join(SEED_FILE);
    let seed_text = fs::read_to_string(&seed_path).map_err(|e| format!("{}: {e}", seed_path.display()))?;
    let seed: Value = serde_json::from_str(&seed_text).map_err(|e| format!("{}: invalid JSON: {e}", seed_path.display()))?;
    let Some(features) = seed.pointer("/features/features").and_then(Value::as_array) else {
        return Ok(());
    };
    let categories = read_categories(&dir.join(CATEGORIES_FILE));
    for feature in features {
        let Some(props) = feature.get("properties").and_then(Value::as_object) else { continue };
        let category = props.get("tl:category").and_then(Value::as_str).unwrap_or("");
        let Some(geometry) = feature.get("geometry").and_then(geo_json_geometry) else { continue };
        let layer_name = categories.iter().find(|(id, _)| id == category).map(|(_, layer)| layer.as_str()).unwrap_or(DEFAULT_LAYER);
        let Some(layer) = project.maps.iter_mut().flat_map(|m| m.layers.iter_mut()).find(|l| l.name == layer_name) else { continue };
        if layer.dataset.geometry_type != geometry.kind() {
            // e.g. the alignment line has no line layer in the prefab schema: keep the
            // template contract and leave it out rather than rewriting a layer's type.
            continue;
        }
        let attrs: Vec<Attr> = layer.dataset.fields.iter().map(|field| attribute_value(props, &field.name, field.ty)).collect();
        layer.dataset.push(Some(geometry), attrs);
    }
    Ok(())
}

/// `category id -> source_layer` pairs from the shipped canonical `categories.toml`.
fn read_categories(path: &Path) -> Vec<(String, String)> {
    let Ok(text) = fs::read_to_string(path) else { return Vec::new() };
    let mut rows = Vec::new();
    let mut in_category = false;
    let mut id: Option<String> = None;
    let mut layer: Option<String> = None;
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line == "[[category]]" {
            if let (Some(id), Some(layer)) = (id.take(), layer.take()) {
                rows.push((id, layer));
            }
            in_category = true;
            continue;
        }
        if line.starts_with('[') {
            in_category = false;
            continue;
        }
        if !in_category {
            continue;
        }
        if let Some(v) = toml_string(line, "id") {
            id = Some(v);
        } else if let Some(v) = toml_string(line, "source_layer") {
            layer = Some(v);
        }
    }
    if let (Some(id), Some(layer)) = (id, layer) {
        rows.push((id, layer));
    }
    rows
}

fn toml_string(line: &str, key: &str) -> Option<String> {
    let (k, v) = line.split_once('=')?;
    if k.trim() != key {
        return None;
    }
    let rest = v.trim().strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn coordinate(value: &Value) -> Option<Coord> {
    let arr = value.as_array()?;
    let x = arr.first()?.as_f64()?;
    let y = arr.get(1)?.as_f64()?;
    Some(Coord::new(x, y))
}

fn coordinate_list(value: &Value) -> Option<Vec<Coord>> {
    value.as_array()?.iter().map(coordinate).collect()
}

fn ring_list(value: &Value) -> Option<Vec<Vec<Coord>>> {
    value.as_array()?.iter().map(coordinate_list).collect()
}

fn geo_json_geometry(geometry: &Value) -> Option<Geometry> {
    let kind = geometry.get("type").and_then(Value::as_str)?;
    let coords = geometry.get("coordinates")?;
    match kind {
        "Point" => Some(Geometry::Point(coordinate(coords)?)),
        "MultiPoint" => Some(Geometry::MultiPoint(coordinate_list(coords)?)),
        "LineString" => Some(Geometry::Line(vec![coordinate_list(coords)?])),
        "MultiLineString" => Some(Geometry::Line(ring_list(coords)?)),
        "Polygon" => Some(Geometry::Polygon(vec![ring_list(coords)?])),
        "MultiPolygon" => {
            let polygons: Option<Vec<Vec<Vec<Coord>>>> = coords.as_array()?.iter().map(ring_list).collect();
            Some(Geometry::Polygon(polygons?))
        }
        _ => None,
    }
}

fn attribute_value(props: &Map<String, Value>, field: &str, ty: FieldType) -> Attr {
    let prefixed = format!("tl:{field}");
    let Some(raw) = props.get(field).or_else(|| props.get(&prefixed)) else {
        return Attr::Null;
    };
    match ty {
        FieldType::Text => match raw {
            Value::String(s) => Attr::Text(s.clone()),
            Value::Number(n) => Attr::Text(n.to_string()),
            Value::Bool(b) => Attr::Text(b.to_string()),
            _ => Attr::Null,
        },
        FieldType::Integer => value_i64(raw).map_or(Attr::Null, Attr::Int),
        FieldType::Double => value_f64(raw).map_or(Attr::Null, Attr::Float),
        FieldType::Boolean => match raw {
            Value::Bool(b) => Attr::Bool(*b),
            Value::String(s) => bool_text(s).map_or(Attr::Null, Attr::Bool),
            _ => Attr::Null,
        },
        FieldType::Date | FieldType::DateTime => Attr::Null,
    }
}

fn value_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        Value::Bool(b) => Some(if *b { 1 } else { 0 }),
        _ => None,
    }
}

fn value_f64(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

fn bool_text(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}
