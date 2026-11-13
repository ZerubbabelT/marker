//! The editor's model, independent of the UI toolkit: open files (`Tab`) with their selection, camera, undo
//! stack and edit operations, snapping, and canvas edits. The GPUI app in `crate::app` draws and drives it.
pub mod edit;
pub mod snap;
pub mod tab;

use crate::canvas::{self, Cam, PageLayout};
use crate::geom::{Color32, Rect, Vec2};
use serde_json::{Value, json};
use tab::Tab;

/// The canvas background when a page sets none.
pub const BG_PANEL: Color32 = Color32::from_rgb(0x28, 0x28, 0x28);

pub fn fmt_num(v: f32) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

pub fn parse_value(s: &str) -> Value {
    let t = s.trim();
    match t.trim_end_matches("px").parse::<f64>() {
        Ok(n) => json!(n),
        Err(_) => json!(t),
    }
}

/// Zoom by `factor` keeping the canvas-local point `anchor` fixed.
pub fn zoom_at(cam: &mut Cam, anchor: Vec2, factor: f32) {
    let z = (cam.zoom * factor).clamp(0.02, 64.0);
    cam.origin = anchor - (anchor - cam.origin) * (z / cam.zoom);
    cam.zoom = z;
}

pub fn fit(layout: &PageLayout, rect: Rect, pad: f32) -> Cam {
    let bounds = layout
        .items
        .iter()
        .filter(|i| i.depth == 0)
        .map(|i| i.rect)
        .reduce(|a, b| a.union(b));
    let Some(b) = bounds else {
        return Cam {
            origin: rect.size() / 2.0,
            zoom: 1.0,
        };
    };
    let zoom = ((rect.width() - pad * 2.0) / b.width())
        .min((rect.height() - pad * 2.0) / b.height())
        .clamp(0.02, 1.0);
    Cam {
        origin: rect.size() / 2.0 - b.center().to_vec2() * zoom,
        zoom,
    }
}

pub fn page_color(tab: &Tab) -> Color32 {
    tab.doc["pages"]
        .as_array()
        .and_then(|ps| ps.iter().find(|p| p["id"] == tab.page.as_str()))
        .and_then(|p| p["canvasColor"].as_str())
        .and_then(|c| canvas::color(c, &canvas::tokens(&tab.doc)))
        .unwrap_or(BG_PANEL)
}

pub fn cursor_color(id: &str) -> Color32 {
    let h = id
        .bytes()
        .fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    Color32::from_hsv((h % 360) as f32 / 360.0, 0.7, 0.95)
}

/// Token names of one kind ("color", "number", "font"), in the file's order. Plain-string tokens are colors.
pub fn token_names(doc: &Value, kind: &str) -> Vec<String> {
    let tokens = doc["theme"]["tokens"].as_object().into_iter().flatten();
    tokens
        .filter(|(_, t)| t["type"].as_str().unwrap_or("color") == kind)
        .map(|(k, _)| k.clone())
        .collect()
}

/// Main components and instance roots are drawn in the component colour.
pub fn is_linked(tab: &Tab, id: &str) -> bool {
    tab.is_component(id)
        || (tab.doc["nodes"][id]["componentId"].is_string()
            && tab.instance_root(id).as_deref() == Some(id))
}

pub fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

pub fn weight_name(w: u32) -> &'static str {
    match w {
        0..=450 => "Regular",
        451..=550 => "Medium",
        551..=650 => "Semibold",
        651..=800 => "Bold",
        _ => "Black",
    }
}
