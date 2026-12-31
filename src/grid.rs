//! CSS grid: its text values, read into what taffy lays out.

use crate::canvas::{align, four, justify, num, split_args, words};
use serde_json::{Map, Value};
use taffy::prelude::*;
use taffy::style::{GridTemplateArea, GridTemplateAreas, GridTemplateRepetition};

/// More tracks than any design has, and few enough that a typo can't take all the memory.
const MOST: i16 = 500;

type Names = Vec<Vec<String>>;
type Template = (Vec<GridTemplateComponent<String>>, Names);

/// Whether a layer places what's in it itself: in a row, a column or a grid.
pub fn lays_out(s: &Map<String, Value>) -> bool {
    is_grid(s) || s.get("display").is_some_and(|v| v == "flex")
}

pub fn is_grid(s: &Map<String, Value>) -> bool {
    s.get("display").is_some_and(|v| v == "grid")
}

/// A value's text; a plain number may be kept as `2.0`.
fn text(v: &Value) -> String {
    match v {
        Value::String(t) => t.trim().to_string(),
        v => num(v).map(|n| n.to_string()).unwrap_or_default(),
    }
}

fn length(w: &str) -> Option<LengthPercentage> {
    let n = |w: &str| w.parse::<f32>().ok().filter(|n| *n >= 0.0);
    if let Some(p) = w.strip_suffix('%') {
        return Some(LengthPercentage::percent(n(p)? / 100.0));
    }
    if let Some(r) = w.strip_suffix("rem") {
        return Some(LengthPercentage::length(n(r)? * 16.0));
    }
    let px = num(&w.into()).filter(|n| *n >= 0.0)?;
    Some(LengthPercentage::length(px))
}

/// One column's or row's size: `200px`, `1fr`, `auto`, `minmax(0, 1fr)`, `fit-content(300px)`…
fn track(w: &str) -> Option<TrackSizingFunction> {
    let call = |name: &str| w.strip_prefix(name)?.strip_suffix(')');
    if let Some(limit) = call("fit-content(") {
        return Some(fit_content(length(limit.trim())?));
    }
    let (min, max) = match call("minmax(").map(split_args) {
        Some(both) => match both[..] {
            [min, max] => (min, max),
            _ => return None,
        },
        None if w.ends_with("fr") => ("auto", w),
        None => (w, w),
    };
    let max = match (max, max.strip_suffix("fr")) {
        (_, Some(n)) => {
            MaxTrackSizingFunction::fr(n.trim().parse().ok().filter(|n: &f32| *n >= 0.0)?)
        }
        ("auto", _) => MaxTrackSizingFunction::auto(),
        ("min-content", _) => MaxTrackSizingFunction::min_content(),
        ("max-content", _) => MaxTrackSizingFunction::max_content(),
        (w, _) => length(w)?.into(),
    };
    let min = match min {
        "auto" => MinTrackSizingFunction::auto(),
        "min-content" => MinTrackSizingFunction::min_content(),
        "max-content" => MinTrackSizingFunction::max_content(),
        w => length(w)?.into(),
    };
    Some(minmax(min, max))
}

/// The items of a track list, and the `[names]` of the lines around them.
fn list<T>(v: &str, item: fn(&str) -> Option<T>) -> Option<(Vec<T>, Names)> {
    let (mut items, mut names, mut rest) = (vec![], vec![vec![]], v.trim());
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('[') {
            let (here, r) = r.split_once(']')?;
            let here = here.split_whitespace().map(String::from);
            names.last_mut()?.extend(here);
            rest = r.trim_start();
            continue;
        }
        let mut depth = 0;
        let end = rest.find(|c: char| {
            depth += i32::from(c == '(') - i32::from(c == ')');
            depth == 0 && (c.is_whitespace() || c == '[')
        });
        let (word, r) = rest.split_at(end.unwrap_or(rest.len()));
        items.push(item(word)?);
        names.push(vec![]);
        rest = r.trim_start();
    }
    Some((items, names))
}

/// `gridTemplateColumns` or `gridTemplateRows`. None when a browser would drop it too, or it needs what isn't here
/// (`subgrid`, `calc()`).
pub fn template(v: &Value) -> Option<Template> {
    let v = text(v);
    if v == "none" {
        return Some(Default::default());
    }
    let out = list(&v, |w| {
        let Some(inner) = w.strip_prefix("repeat(") else {
            return Some(GridTemplateComponent::Single(track(w)?));
        };
        let (count, tracks) = inner.strip_suffix(')')?.split_once(',')?;
        let count = match count.trim() {
            "auto-fill" => RepetitionCount::AutoFill,
            "auto-fit" => RepetitionCount::AutoFit,
            n => RepetitionCount::Count(n.parse().ok().filter(|n| (1..=MOST as u16).contains(n))?),
        };
        let (tracks, line_names) = list(tracks, track)?;
        (!tracks.is_empty()).then_some(GridTemplateComponent::Repeat(GridTemplateRepetition {
            count,
            tracks,
            line_names,
        }))
    })?;
    // As many as fit: only possible once, and among sizes that are known.
    let auto = out.0.iter().filter(|t| t.is_auto_repetition()).count();
    let known = |t: &GridTemplateComponent<String>| match t {
        GridTemplateComponent::Single(t) => t.has_fixed_component(),
        GridTemplateComponent::Repeat(r) => r.tracks.iter().all(|t| t.has_fixed_component()),
    };
    (auto == 0 || auto == 1 && out.0.iter().all(known)).then_some(out)
}

/// `gridTemplateAreas`: a quoted row of names for each row. None when an area isn't a rectangle.
pub fn areas(v: &Value) -> Option<GridTemplateAreas<String>> {
    let v = text(v).replace('\'', "\"");
    let rows: Vec<Vec<&str>> = v
        .split('"')
        .skip(1)
        .step_by(2)
        .map(|r| r.split_whitespace().collect())
        .collect();
    let columns = rows.first()?.len();
    if columns == 0 || rows.iter().any(|r| r.len() != columns) {
        return None;
    }
    let mut areas: Vec<GridTemplateArea<String>> = vec![];
    for (y, row) in rows.iter().enumerate() {
        for (x, name) in row.iter().enumerate() {
            let (x, y) = (x as u16 + 1, y as u16 + 1);
            if name.starts_with('.') {
                continue;
            }
            match areas.iter_mut().find(|a| a.name == *name) {
                Some(a) => {
                    a.row_end = a.row_end.max(y + 1);
                    a.column_start = a.column_start.min(x);
                    a.column_end = a.column_end.max(x + 1);
                }
                None => areas.push(GridTemplateArea {
                    name: name.to_string(),
                    row_start: y,
                    row_end: y + 1,
                    column_start: x,
                    column_end: x + 1,
                }),
            }
        }
    }
    let whole = |a: &GridTemplateArea<String>| {
        rows[a.row_start as usize - 1..a.row_end as usize - 1]
            .iter()
            .flat_map(|r| &r[a.column_start as usize - 1..a.column_end as usize - 1])
            .all(|n| *n == a.name)
    };
    areas.iter().all(whole).then_some(GridTemplateAreas {
        row_count: rows.len() as u16,
        column_count: columns as u16,
        areas,
    })
}

/// Whether a line is given by a name, which then stands for both ends.
fn named(v: &str) -> bool {
    v != "auto" && !v.starts_with("span ") && v.starts_with(|c: char| c.is_alphabetic() || c == '_')
}

/// Where an item starts or ends: `2`, `-1`, `span 2`, `header`.
fn place(v: &str) -> GridPlacement<String> {
    let n = |w: &str| w.parse::<i16>().ok().map(|n| n.clamp(-MOST, MOST));
    match v.strip_prefix("span ").map(str::trim) {
        Some(w) => match n(w) {
            Some(n) => GridPlacement::Span(n.max(1) as u16),
            None => GridPlacement::NamedSpan(w.into(), 1),
        },
        None if named(v) => GridPlacement::NamedLine(v.into(), 0),
        None => n(v).filter(|n| *n != 0).map_or(GridPlacement::Auto, line),
    }
}

/// An item's `gridRow` and `gridColumn`, from those, `gridArea` and the `…Start` and `…End` ones.
fn placement(s: &Map<String, Value>) -> [Line<GridPlacement<String>>; 2] {
    let get = |k: &str| s.get(k).filter(|v| !v.is_null()).map(text);
    let part = |v: &str, i: usize| v.split('/').nth(i).map(|p| p.trim().to_string());
    let area = get("gridArea").unwrap_or_default();
    [("gridRow", 0), ("gridColumn", 1)].map(|(k, i)| {
        let own = get(k);
        let start = match &own {
            Some(v) => part(v, 0),
            // `gridArea` is row / column / row end / column end; what's left out repeats a name.
            None => part(&area, i).or_else(|| part(&area, 0).filter(|v| named(v))),
        };
        let end = match &own {
            Some(v) => part(v, 1),
            None => part(&area, i + 2),
        };
        let end = end.or_else(|| start.clone().filter(|v| named(v)));
        Line {
            start: place(&get(&format!("{k}Start")).or(start).unwrap_or_default()),
            end: place(&get(&format!("{k}End")).or(end).unwrap_or_default()),
        }
    })
}

/// Sets everything grid in `st`, for a grid as for what's inside one.
pub fn style(st: &mut Style, s: &Map<String, Value>) {
    [st.grid_row, st.grid_column] = placement(s);
    // "align justify", or one for both.
    let both = |k: &str, i: usize| s.get(k).and_then(four).map(|v| v[i].clone());
    let own = |k: &str, all: &str, i: usize| s.get(k).cloned().or_else(|| both(all, i));
    st.align_items = align(own("alignItems", "placeItems", 0).as_ref()).unwrap_or(st.align_items);
    st.justify_items =
        align(own("justifyItems", "placeItems", 1).as_ref()).unwrap_or(st.justify_items);
    st.align_self = align(own("alignSelf", "placeSelf", 0).as_ref());
    st.justify_self = align(own("justifySelf", "placeSelf", 1).as_ref());
    st.align_content =
        justify(own("alignContent", "placeContent", 0).as_ref()).unwrap_or(st.align_content);
    st.justify_content =
        justify(own("justifyContent", "placeContent", 1).as_ref()).unwrap_or(st.justify_content);
    if !is_grid(s) {
        return;
    }
    let tracks = |k: &str| s.get(k).and_then(template).unwrap_or_default();
    (st.grid_template_rows, st.grid_template_row_names) = tracks("gridTemplateRows");
    (st.grid_template_columns, st.grid_template_column_names) = tracks("gridTemplateColumns");
    st.grid_template_areas = s.get("gridTemplateAreas").and_then(areas);
    let auto = |k: &str| Some(list(&text(s.get(k)?), track)?.0);
    st.grid_auto_rows = auto("gridAutoRows").unwrap_or_default();
    st.grid_auto_columns = auto("gridAutoColumns").unwrap_or_default();
    let flow = s.get("gridAutoFlow").map(text).unwrap_or_default();
    let has = |w| words(&flow).any(|x| x == w);
    st.grid_auto_flow = match (has("column"), has("dense")) {
        (false, false) => GridAutoFlow::Row,
        (true, false) => GridAutoFlow::Column,
        (false, true) => GridAutoFlow::RowDense,
        (true, true) => GridAutoFlow::ColumnDense,
    };
}

/// How many equal columns (or rows) a template has, when that's all it says: `repeat(3, 1fr)`.
pub fn equal(v: &Value) -> Option<u16> {
    match &template(v)?.0[..] {
        [GridTemplateComponent::Repeat(r)] => match (r.count, &r.tracks[..]) {
            (RepetitionCount::Count(n), [t]) if t.max_sizing_function().is_fr() => Some(n),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_a_browser_refuses_is_none() {
        for ok in [
            "none",
            "200px 1fr auto",
            "[a] 1fr [b c] minmax(10rem, 20%) [d]",
            "repeat(auto-fit, minmax(160px, 1fr))",
            "repeat(2, 10px [x] 1fr) fit-content(80px)",
        ] {
            assert!(template(&json!(ok)).is_some(), "{ok}");
        }
        for bad in [
            "subgrid",
            "1fr -5px",
            "repeat(0, 1fr)",
            "repeat(60000, 1fr)",
            "repeat(auto-fill, 1fr)",
            "minmax(1fr, 10px)",
            "repeat(2, 1fr",
            "[a 1fr",
            "1fr) 2px",
        ] {
            assert!(template(&json!(bad)).is_none(), "{bad}");
        }
        assert_eq!(equal(&json!("repeat(3,1fr)")), Some(3));
        assert_eq!(equal(&json!("repeat(3, 40px)")), None);
        assert!(areas(&json!("'a a' 'b .'")).is_some());
        assert!(areas(&json!("'a a' 'b a'")).is_none(), "an L");
        assert!(areas(&json!("'a a' 'b'")).is_none(), "uneven rows");
        assert!(areas(&json!("none")).is_none());
    }
}
