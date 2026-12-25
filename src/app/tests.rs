//! UI tests: the real workspace in a GPUI test window, driven by mouse and keyboard events.
use super::*;
use crate::{canvas, editor::tab::Tool};
use gpui_kit::{
    Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext, VisualTestContext, point,
};

fn open<'a>(
    cx: &'a mut TestAppContext,
    tag: &str,
) -> (
    Entity<Workspace>,
    &'a mut VisualTestContext,
    server::TestData,
    tokio::runtime::Runtime,
) {
    let guard = server::test_data(tag);
    std::fs::create_dir_all(server::data_dir()).unwrap();
    std::fs::write(
        server::data_dir().join("welcome.json"),
        doc::welcome_file("welcome").to_string(),
    )
    .unwrap();
    cx.update(setup);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let srv = server::App::default();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    rt.spawn(server::serve(srv.clone(), addr.clone()));
    std::thread::sleep(std::time::Duration::from_millis(100));
    let handle = rt.handle().clone();
    let (ws, vcx) = cx.add_window_view(|window, cx| Workspace::new(srv, handle, window, cx));
    frame(vcx);
    (ws, vcx, guard, rt)
}

/// Draw until the canvas knows its size and camera.
fn frame(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

fn tab<R>(ws: &Entity<Workspace>, cx: &mut VisualTestContext, f: impl FnOnce(&Tab) -> R) -> R {
    cx.update(|_, app| f(ws.read(app).tab().unwrap()))
}

fn style(ws: &Entity<Workspace>, cx: &mut VisualTestContext, id: &str, k: &str) -> Value {
    tab(ws, cx, |t| t.doc["nodes"][id]["styles"][k].clone())
}

/// Screen point of world point `w`.
fn at(
    ws: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    x: f32,
    y: f32,
) -> gpui_kit::Point<gpui_kit::Pixels> {
    let p = tab(ws, cx, |t| {
        t.screen_cam.expect("canvas drawn").pos(Pos2::new(x, y))
    });
    point(px(p.x), px(p.y))
}

fn drag(
    cx: &mut VisualTestContext,
    a: gpui_kit::Point<gpui_kit::Pixels>,
    b: gpui_kit::Point<gpui_kit::Pixels>,
    m: Modifiers,
) {
    cx.simulate_mouse_move(a, None, m);
    cx.simulate_mouse_down(a, MouseButton::Left, m);
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        cx.simulate_mouse_move(a + (b - a) * t, MouseButton::Left, m);
    }
    cx.simulate_mouse_up(b, MouseButton::Left, m);
    frame(cx);
}

fn click(
    cx: &mut VisualTestContext,
    p: gpui_kit::Point<gpui_kit::Pixels>,
    m: Modifiers,
    count: usize,
) {
    cx.simulate_mouse_move(p, None, m);
    cx.simulate_event(MouseDownEvent {
        position: p,
        modifiers: m,
        button: MouseButton::Left,
        click_count: count,
        first_mouse: false,
    });
    cx.simulate_event(MouseUpEvent {
        position: p,
        modifiers: m,
        button: MouseButton::Left,
        click_count: count,
    });
    frame(cx);
}

fn shift() -> Modifiers {
    Modifiers {
        shift: true,
        ..Default::default()
    }
}

#[gpui_kit::test]
fn drag_moves_an_artboard_in_one_undo_step(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-drag");
    let zoom = tab(&ws, cx, |t| t.screen_cam.unwrap().zoom);
    let a = at(&ws, cx, 700.0, 120.0);
    drag(cx, a, a + point(px(100.), px(0.)), Modifiers::default());
    let left = canvas::num(&style(&ws, cx, "hello", "left")).unwrap();
    assert!((left - 100.0 / zoom).abs() < 2.0, "left = {left}");
    let saved = cx.update(|_, app| {
        ws.read(app).server.doc("welcome")["nodes"]["hello"]["styles"]["left"].clone()
    });
    assert_eq!(
        saved,
        style(&ws, cx, "hello", "left"),
        "persisted on the server"
    );
    assert_eq!(tab(&ws, cx, |t| t.undo.len()), 1);

    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(style(&ws, cx, "hello", "left"), json!(0));
    cx.simulate_keystrokes("ctrl-shift-z");
    assert!((canvas::num(&style(&ws, cx, "hello", "left")).unwrap() - left).abs() < 0.5);
}

#[gpui_kit::test]
fn resizing_artboard_reflows_children_during_drag(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-resize-reflow");
    ws.update(cx, |w, cx| {
        w.with_tab(cx, |t, _| t.select(Some("hello".into())));
    });
    frame(cx);

    let before = tab(&ws, cx, |t| t.layout.rect("label").unwrap().min.y);
    let start = at(&ws, cx, 1440.0, 900.0);
    let end = at(&ws, cx, 1440.0, 500.0);
    cx.simulate_mouse_move(start, None, Modifiers::default());
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    frame(cx);

    let (after, recomputed) = tab(&ws, cx, |t| {
        (
            t.layout.rect("label").unwrap().min.y,
            canvas::layout_page(&t.doc, &t.page)
                .rect("label")
                .unwrap()
                .min
                .y,
        )
    });
    assert_ne!(
        recomputed, before,
        "the resized document should reflow when its layout is rebuilt"
    );
    assert_ne!(
        after, before,
        "children should reflow as the artboard resizes"
    );
}

#[gpui_kit::test]
fn dragging_inside_a_selected_artboard_moves_the_artboard(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-drag-selected");
    ws.update(cx, |w, cx| {
        w.with_tab(cx, |t, _| t.select(Some("hello".into())));
    });
    frame(cx);

    let left = canvas::num(&style(&ws, cx, "hello", "left")).unwrap();
    // Grab the artboard by its child, not by empty space.
    let c = tab(&ws, cx, |t| t.layout.rect("label").unwrap().center());
    let start = at(&ws, cx, c.x, c.y);
    let end = at(&ws, cx, c.x + 100.0, c.y);
    cx.simulate_mouse_move(start, None, Modifiers::default());
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    frame(cx);

    let moved = canvas::num(&style(&ws, cx, "hello", "left")).unwrap() - left;
    assert!((moved - 100.0).abs() < 1.0, "the artboard moved by {moved}");
    assert!(tab(&ws, cx, |t| t.is_selected("hello")));
}

#[gpui_kit::test]
fn scrubbing_one_color_is_one_undo_step(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-coalesce");
    let before = style(&ws, cx, "hello", "background");
    let set = |cx: &mut VisualTestContext, key: &str, v: &str| {
        let (key, v) = (key.to_string(), json!(v));
        ws.update(cx, |w, cx| {
            w.with_tab(cx, |t, s| t.set_style(s, "hello", &key, Some(v)))
        });
    };
    // A color-picker drag: many quick edits of one style.
    for c in ["#111111", "#222222", "#333333"] {
        set(cx, "background", c);
    }
    assert_eq!(tab(&ws, cx, |t| t.undo.len()), 1, "one step for the drag");
    // A different style starts a new step.
    set(cx, "color", "#444444");
    assert_eq!(tab(&ws, cx, |t| t.undo.len()), 2);

    let undo = |cx: &mut VisualTestContext| ws.update(cx, |w, cx| w.with_tab(cx, |t, s| t.undo(s)));
    undo(cx);
    undo(cx);
    assert_eq!(style(&ws, cx, "hello", "background"), before);
    ws.update(cx, |w, cx| w.with_tab(cx, |t, s| t.redo(s)));
    assert_eq!(style(&ws, cx, "hello", "background"), json!("#333333"));
    // After an undo/redo the same edit starts a new step, so it stays undoable.
    set(cx, "background", "#555555");
    assert_eq!(tab(&ws, cx, |t| t.undo.len()), 2);
}

#[gpui_kit::test]
fn undo_after_a_radius_drag_restores_the_old_radius(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-radius-undo");
    let before = style(&ws, cx, "hello", "borderRadius");
    ws.update(cx, |w, cx| {
        for v in [4.0, 9.0, 12.0] {
            w.slide_radius("hello", v, false, cx);
        }
        w.slide_radius("hello", 12.0, true, cx);
    });
    assert_eq!(style(&ws, cx, "hello", "borderRadius"), json!(12.0));
    // Something else, then undo both.
    ws.update(cx, |w, cx| {
        w.with_tab(cx, |t, s| {
            t.set_style(s, "hello", "color", Some(json!("#444444")))
        })
    });
    for _ in 0..2 {
        ws.update(cx, |w, cx| w.with_tab(cx, |t, s| t.undo(s)));
    }
    assert_eq!(style(&ws, cx, "hello", "borderRadius"), before);
}

#[gpui_kit::test]
fn an_agent_edit_shows_its_artboard_working(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-working");
    // An MCP client (sends as 0) edits a layer inside the "hello" artboard.
    cx.update(|_, app| {
        let srv = ws.read(app).server.clone();
        srv.apply(
            "welcome",
            0,
            &[json!({ "type": "add", "path": "/nodes/label/styles/color", "value": "#ff0000" })],
        );
    });
    ws.update(cx, |w, _| {
        let srv = w.server.clone();
        w.tab_mut().unwrap().poll(&srv)
    });
    assert_eq!(tab(&ws, cx, |t| t.working_alpha("hello")), Some(1.0));
    assert!(tab(&ws, cx, |t| t.is_working()));
    assert_eq!(
        tab(&ws, cx, |t| t.working_alpha("label")),
        None,
        "only artboards"
    );

    // The rain stays in range, moves over time, and holds still with reduced motion.
    let vals: Vec<f32> = (0..40)
        .map(|i| super::canvas::rain("hello", 3, 0, i as f32 * 0.05, false))
        .collect();
    assert!(vals.iter().all(|v| (0.0..=1.0).contains(v)));
    assert!(vals.iter().any(|&v| v > 0.9) && vals.iter().any(|&v| v < 0.05));
    assert_eq!(super::canvas::rain("hello", 3, 1, 1.23, true), 0.6);
}

#[gpui_kit::test]
fn a_terminal_agents_requests_undo_one_by_one(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-mcp-undo");
    let was = style(&ws, cx, "label", "color");
    // All queued before the app looks, as when its window is hidden.
    let send = |cx: &mut VisualTestContext, at: u64, path: &str, value: Value| {
        let edit = json!({ "type": "add", "path": path, "value": value });
        let msg =
            json!({ crate::server::T: crate::server::FILE_EDIT_BATCH, "edits": [edit], "at": at });
        cx.update(|_, app| ws.read(app).server.broadcast("welcome", 0, msg));
    };
    send(cx, 1_000, "/nodes/label/styles/color", json!("#111111"));
    send(cx, 5_000, "/nodes/label/styles/color", json!("#222222"));
    send(cx, 60_000, "/nodes/label/styles/color", json!("#333333"));
    ws.update(cx, |w, _| {
        let srv = w.server.clone();
        w.tab_mut().unwrap().poll(&srv)
    });
    assert_eq!(style(&ws, cx, "label", "color"), "#333333");
    let undo = |cx: &mut VisualTestContext| ws.update(cx, |w, cx| w.with_tab(cx, |t, s| t.undo(s)));
    undo(cx);
    assert_eq!(style(&ws, cx, "label", "color"), "#222222");
    undo(cx);
    assert_eq!(style(&ws, cx, "label", "color"), was);
}

#[gpui_kit::test]
fn frame_and_text_tools_create_layers(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-tools");
    let p = at(&ws, cx, 700.0, 120.0);
    click(cx, p, Modifiers::default(), 1); // focus the canvas
    cx.simulate_keystrokes("f");
    assert!(tab(&ws, cx, |t| t.tool == Tool::Frame));
    // Draw in the empty strip under the artboards, wherever the canvas puts it.
    let (r, zoom) = cx.update(|_, app| {
        let ws = ws.read(app);
        (ws.canvas.rect(), ws.tab().unwrap().screen_cam.unwrap().zoom)
    });
    let p0 = point(px(r.min.x + 20.0), px(r.max.y - 120.0));
    let p1 = p0 + point(px(160.), px(100.));
    drag(cx, p0, p1, Modifiers::default());
    let frame_id = tab(&ws, cx, |t| t.selection.clone()).expect("new frame selected");
    let w = canvas::num(&style(&ws, cx, &frame_id, "width")).unwrap();
    assert!((w - 160.0 / zoom).abs() < 2.0 / zoom, "width = {w}");
    assert!(tab(&ws, cx, |t| t.is_root(&frame_id)));

    // Text tool: click inside the new frame, type, Escape commits it.
    cx.simulate_keystrokes("t");
    click(cx, p0 + point(px(80.), px(50.)), Modifiers::default(), 1);
    cx.simulate_keystrokes("h i space t h e r e backspace e");
    cx.simulate_keystrokes("escape");
    frame(cx);
    let kids = tab(&ws, cx, |t| doc::children(&t.doc, &frame_id));
    assert_eq!(kids.len(), 1);
    assert_eq!(
        tab(&ws, cx, |t| t.doc["nodes"][&kids[0]]["textValue"].clone()),
        "hi there"
    );
    assert!(tab(&ws, cx, |t| t.editing.is_none()));
}

#[gpui_kit::test]
fn marquee_shift_click_delete_and_group(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-select");
    let roots = tab(&ws, cx, |t| doc::children(&t.doc, &t.page));
    assert!(roots.len() >= 2);
    // A marquee from empty canvas over everything selects every artboard.
    let r = cx.update(|_, app| ws.read(app).canvas.rect());
    let (a, b) = (
        point(px(r.min.x + 4.0), px(r.min.y + 4.0)),
        point(px(r.max.x - 4.0), px(r.max.y - 4.0)),
    );
    drag(cx, a, b, Modifiers::default());
    assert_eq!(tab(&ws, cx, |t| t.selected().len()), roots.len());

    // Shift-click takes one out; a plain click selects just that one.
    let hello = at(&ws, cx, 700.0, 120.0);
    click(cx, hello, shift(), 1);
    assert!(!tab(&ws, cx, |t| t.is_selected("hello")));
    click(cx, hello, Modifiers::default(), 1);
    assert_eq!(tab(&ws, cx, |t| t.selected()), vec!["hello".to_string()]);

    // Delete, undo; Ctrl+G wraps it in a group.
    cx.simulate_keystrokes("delete");
    assert!(tab(&ws, cx, |t| t.doc["nodes"].get("hello").is_none()));
    cx.simulate_keystrokes("ctrl-z");
    assert!(tab(&ws, cx, |t| t.doc["nodes"].get("hello").is_some()));
    click(cx, hello, Modifiers::default(), 1);
    cx.simulate_keystrokes("ctrl-g");
    let group = tab(&ws, cx, |t| t.selection.clone()).unwrap();
    assert_ne!(group, "hello");
    assert_eq!(
        tab(&ws, cx, |t| crate::canvas::parent_of(&t.doc, "hello")),
        Some(group)
    );
}

#[gpui_kit::test]
fn comment_tool_places_a_comment_and_its_pin_reopens_it(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-comment");
    cx.update(|_, app| ws.update(app, |ws, cx| ws.with_tab(cx, |t, _| t.tool = Tool::Comment)));
    // An empty spot of canvas: just inside its bottom-left corner.
    let r = tab(&ws, cx, |t| t.canvas_rect.unwrap());
    let p = point(px(r.left() + 40.0), px(r.bottom() - 40.0));
    click(cx, p, Modifiers::default(), 1);
    assert!(
        cx.update(|_, app| matches!(ws.read(app).comment, Some(comments::Popover::New { .. }))),
        "composer open"
    );
    cx.simulate_input("Tighten this");
    cx.simulate_keystrokes("enter");
    frame(cx);
    let all = tab(&ws, cx, |t| t.doc["comments"].clone());
    let (id, c) = all
        .as_object()
        .unwrap()
        .iter()
        .next()
        .expect("comment saved");
    assert_eq!(c["text"], "Tighten this");
    // Its pin sits with its bottom-left on the spot: a click just inside opens the thread.
    let pin = p + point(px(8.), px(-8.));
    click(cx, pin, Modifiers::default(), 1);
    assert!(cx.update(
        |_, app| matches!(&ws.read(app).comment, Some(comments::Popover::Open(o)) if o == id)
    ));
}

#[gpui_kit::test]
fn pen_clicks_draw_a_path_that_closes_on_its_first_point(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-pen");
    cx.update(|_, app| ws.update(app, |ws, cx| ws.with_tab(cx, |t, _| t.tool = Tool::Pen)));
    let r = tab(&ws, cx, |t| t.canvas_rect.unwrap());
    let a = point(px(r.left() + 40.0), px(r.bottom() - 40.0));
    for p in [a, a + point(px(60.), px(-30.)), a + point(px(90.), px(0.))] {
        click(cx, p, Modifiers::default(), 1);
    }
    click(cx, a, Modifiers::default(), 1);
    let id = tab(&ws, cx, |t| t.selection.clone()).expect("path selected");
    let html = tab(&ws, cx, |t| doc::to_html(&t.doc, &id));
    assert!(html.contains("<path d=\"M0 "), "{html}");
    assert!(html.contains(" Z\""), "closed: {html}");
    assert!(tab(&ws, cx, |t| t.tool == Tool::Select));
}

#[gpui_kit::test]
fn pen_drag_pulls_a_curve_handle(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-pen-curve");
    cx.update(|_, app| ws.update(app, |ws, cx| ws.with_tab(cx, |t, _| t.tool = Tool::Pen)));
    let r = tab(&ws, cx, |t| t.canvas_rect.unwrap());
    let a = point(px(r.left() + 40.0), px(r.bottom() - 60.0));
    drag(cx, a, a + point(px(0.), px(30.)), Modifiers::default());
    let b = a + point(px(120.), px(0.));
    click(cx, b, Modifiers::default(), 1);
    click(cx, b, Modifiers::default(), 2);
    let id = tab(&ws, cx, |t| t.selection.clone()).expect("path selected");
    let d = tab(&ws, cx, |t| {
        t.doc["nodes"][&id]["pathData"]
            .as_str()
            .unwrap()
            .to_string()
    });
    assert!(d.contains('C') && !d.ends_with('Z'), "{d}");
}

#[gpui_kit::test]
fn a_rotated_artboard_resizes_along_its_own_axis_from_the_far_edge(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-rot-resize");
    cx.update(|_, app| {
        ws.update(app, |ws, cx| {
            ws.with_tab(cx, |t, s| {
                let e = json!({ "type": "add", "path": "/nodes/hello/styles/rotate", "value": "90deg" });
                t.commit(s, vec![e]);
                t.select(Some("hello".into()));
            })
        })
    });
    frame(cx);
    let sc = tab(&ws, cx, |t| t.screen_cam.unwrap());
    let (r, xf) = tab(&ws, cx, |t| {
        (t.layout.rect("hello").unwrap(), t.layout.xf("hello"))
    });
    let w0 = r.width();
    let west = xf.apply(Pos2::new(r.left(), r.center().y));
    // Turned 90°, the east edge's middle handle sits at the bottom on screen.
    let east = sc.pos(xf.apply(Pos2::new(r.right(), r.center().y)));
    let a = point(px(east.x), px(east.y));
    drag(cx, a, a + point(px(0.), px(40.)), Modifiers::default());
    let w1 = canvas::num(&style(&ws, cx, "hello", "width")).unwrap();
    assert!(
        (w1 - (w0 + 40.0 / sc.zoom)).abs() < 2.0,
        "width {w0} -> {w1}"
    );
    let (r, xf) = tab(&ws, cx, |t| {
        (t.layout.rect("hello").unwrap(), t.layout.xf("hello"))
    });
    let west_now = xf.apply(Pos2::new(r.left(), r.center().y));
    assert!(
        (west_now - west).length() < 2.0,
        "west edge stayed: {west:?} -> {west_now:?}"
    );
}

#[gpui_kit::test]
fn double_click_a_path_and_drag_its_point(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-path-edit");
    cx.update(|_, app| ws.update(app, |ws, cx| ws.with_tab(cx, |t, _| t.tool = Tool::Pen)));
    let r = tab(&ws, cx, |t| t.canvas_rect.unwrap());
    let a = point(px(r.left() + 40.0), px(r.bottom() - 40.0));
    let (b, c) = (a + point(px(60.), px(-60.)), a + point(px(120.), px(0.)));
    for p in [a, b, c, a] {
        click(cx, p, Modifiers::default(), 1);
    }
    let id = tab(&ws, cx, |t| t.selection.clone()).unwrap();
    let inside = a + point(px(60.), px(-15.));
    click(cx, inside, Modifiers::default(), 1);
    click(cx, inside, Modifiers::default(), 2);
    assert_eq!(tab(&ws, cx, |t| t.path_edit.clone()), Some(id.clone()));
    let d0 = tab(&ws, cx, |t| t.doc["nodes"][&id]["pathData"].clone());
    drag(cx, b, b + point(px(0.), px(-30.)), Modifiers::default());
    let tip = tab(&ws, cx, |t| t.path_anchors(&id)[1]);
    let sc = tab(&ws, cx, |t| t.screen_cam.unwrap());
    let want = sc.world(Pos2::new(f32::from(b.x), f32::from(b.y) - 30.0));
    assert!((tip - want).length() < 1.5, "{tip:?} vs {want:?}");
    assert_ne!(
        tab(&ws, cx, |t| t.doc["nodes"][&id]["pathData"].clone()),
        d0
    );
}

#[gpui_kit::test]
fn create_svg_places_it_at_its_own_size(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-svg");
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="red"/></svg>"#;
    cx.update(|_, app| {
        ws.update(app, |ws, cx| {
            let srv = ws.server.clone();
            ws.with_tab(cx, |t, _| assert!(t.add_svg(&srv, svg, Pos2::ZERO, "logo")));
        })
    });
    let id = tab(&ws, cx, |t| t.selection.clone()).expect("placed layer selected");
    assert_eq!(
        tab(&ws, cx, |t| t.doc["nodes"][&id]["label"].clone()),
        json!("logo")
    );
    assert_eq!(style(&ws, cx, &id, "width"), json!(40.0));
    assert_eq!(style(&ws, cx, &id, "height"), json!(20.0));
}

#[gpui_kit::test]
fn a_locked_layer_lets_clicks_through_to_its_parent(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-lock");
    let label = tab(&ws, cx, |t| t.layout.rect("label").unwrap().center());
    let parent = tab(&ws, cx, |t| canvas::parent_of(&t.doc, "label")).unwrap();
    cx.update(|_, app| {
        ws.update(app, |ws, cx| {
            let edit = json!({ "type": "add", "path": "/nodes/label/isLocked", "value": true });
            ws.with_tab(cx, |t, s| t.commit(s, vec![edit]));
        })
    });
    frame(cx);
    let p = at(&ws, cx, label.x, label.y);
    click(cx, p, Modifiers::default(), 1);
    assert_eq!(tab(&ws, cx, |t| t.selection.clone()), Some(parent));
}

#[gpui_kit::test]
fn double_click_drills_in_and_edits_text(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-dbl");
    let label = tab(&ws, cx, |t| t.layout.rect("label").unwrap().center());
    let p = at(&ws, cx, label.x, label.y);
    // A click inside an artboard picks its top-level child; a double-click on text edits it.
    click(cx, p, Modifiers::default(), 1);
    assert_eq!(
        tab(&ws, cx, |t| t.selection.clone()).as_deref(),
        Some("label")
    );
    click(cx, p, Modifiers::default(), 2);
    assert_eq!(
        tab(&ws, cx, |t| t.editing.as_ref().map(|e| e.id.clone())).as_deref(),
        Some("label")
    );
    cx.simulate_keystrokes("end x escape");
    frame(cx);
    let text = tab(&ws, cx, |t| {
        t.doc["nodes"]["label"]["textValue"]
            .as_str()
            .unwrap()
            .to_string()
    });
    assert!(text.ends_with('x'), "{text}");
}

#[gpui_kit::test]
fn agent_turn_edits_live_and_undoes_in_one_step(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-agent");
    // A stand-in for `claude -p`: calls two tools over MCP and streams Claude Code's JSON lines.
    let dir = std::env::var("XDG_DATA_HOME").unwrap();
    let script = format!("{dir}/claude");
    std::fs::write(&script, r##"#!/usr/bin/env python3
import sys, json, urllib.request
args = sys.argv[1:]
if args == ["--version"]: print("fake"); sys.exit(0)
sys.stdin.readline()
out = lambda v: print(json.dumps(v), flush=True)
out({"type": "system", "subtype": "init", "session_id": "s1"})
url = json.loads(args[args.index("--mcp-config") + 1])["mcpServers"]["marker"]["url"]
http = urllib.request.build_opener(urllib.request.ProxyHandler({}))
def call(name, a):
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": a}}).encode()
    http.open(urllib.request.Request(url, body, {"content-type": "application/json"})).read()
result = lambda i, c: out({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": i, "content": c}]}})
out({"type": "assistant", "message": {"content": [{"type": "thinking", "thinking": "The dot is blue."}]}})
out({"type": "assistant", "message": {"content": [{"type": "text", "text": "On **it**."}]}})
out({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t1", "name": "mcp__marker__update_styles", "input": {"nodeIds": ["dot"]}}]}})
call("update_styles", {"nodeIds": ["dot"], "styles": {"background": "#FF0000"}})
result("t1", [{"type": "text", "text": "ok"}])
out({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t2", "name": "mcp__marker__set_text_content", "input": {"nodeId": "label"}}]}})
call("set_text_content", {"nodeId": "label", "text": "BY THE AGENT"})
result("t2", [{"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg=="}}])
out({"type": "assistant", "message": {"content": [{"type": "text", "text": "Done."}]}})
out({"type": "result", "subtype": "success", "is_error": False, "result": "Done.", "duration_ms": 33000})
"##).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    unsafe { std::env::set_var("MARKER_CLAUDE", &script) };

    let said = run_turn(&ws, cx, "Make the dot red");
    unsafe { std::env::remove_var("MARKER_CLAUDE") };
    assert!(
        said[1].starts_with("Thought for") && said[1].ends_with("\nThe dot is blue."),
        "{said:?}"
    );
    assert_eq!(
        [&said[..1], &said[2..]].concat(),
        [
            "Make the dot red",
            "On **it**.",
            "update styles",
            "set text content",
            "Done.",
            "Designed for 33s"
        ]
    );
    assert_eq!(cx.update(|_, app| ws.read(app).side), Side::Agent);
    assert!(
        cx.update(|_, app| ws.read(app).agent.has_shot(0, 4)),
        "the screenshot it returned is shown"
    );
    assert_eq!(style(&ws, cx, "dot", "background"), "#FF0000");
    assert_eq!(
        tab(&ws, cx, |t| t.doc["nodes"]["label"]["textValue"].clone()),
        "BY THE AGENT"
    );

    // The whole turn is one undo step.
    let r = cx.update(|_, app| ws.read(app).canvas.rect());
    click(
        cx,
        point(px(r.min.x + 4.0), px(r.min.y + 4.0)),
        Modifiers::default(),
        1,
    );
    assert_eq!(
        tab(&ws, cx, |t| t.undo.len()),
        1,
        "one undo step for the turn"
    );
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(style(&ws, cx, "dot", "background"), "#1D4ED8");
    assert_eq!(
        tab(&ws, cx, |t| t.doc["nodes"]["label"]["textValue"].clone()),
        "ISSUE NO. 01 — FIRST WORDS"
    );
}

/// Runs the open chat's turn to its end and returns the chat's rows.
fn run_turn(ws: &Entity<Workspace>, cx: &mut VisualTestContext, prompt: &str) -> Vec<String> {
    cx.update(|window, app| {
        ws.update(app, |ws, cx| {
            ws.agent
                .input
                .update(cx, |s, cx| s.set_value(prompt.to_string(), window, cx));
            ws.send(window, cx);
        })
    });
    for _ in 0..500 {
        frame(cx);
        if !tab(ws, cx, |t| t.agent_busy()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    frame(cx);
    tab(ws, cx, |t| {
        t.chat().log.iter().map(|(_, s)| s.clone()).collect()
    })
}

/// The same without the "Designed for 1s" row, which only a slow computer adds.
fn codex_turn(ws: &Entity<Workspace>, cx: &mut VisualTestContext, prompt: &str) -> Vec<String> {
    let mut said = run_turn(ws, cx, prompt);
    said.retain(|s| !s.starts_with("Designed for"));
    said
}

#[gpui_kit::test]
fn a_codex_turn_runs_and_resumes(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-codex");
    // A stand-in for `codex exec`, printing lines copied from Codex 0.180.0. It answers with its arguments.
    let dir = std::env::var("XDG_DATA_HOME").unwrap();
    let script = format!("{dir}/codex");
    std::fs::write(&script, r##"#!/usr/bin/env python3
import sys, json
args, prompt = sys.argv[1:], sys.stdin.read()
images = [open(a[8:], "rb").read(4) for a in args if a.startswith("--image=")]
out = lambda v: print(json.dumps(v), flush=True)
out({"type": "thread.started", "thread_id": "t1"})
if "fail" in prompt:
    out({"type": "error", "message": "Reconnecting... 1/5"})
    out({"type": "turn.failed", "error": {"message": "You have hit your usage limit."}})
    sys.exit(1)
call = {"id": "item_1", "type": "mcp_tool_call", "server": "marker", "tool": "get_screenshot", "arguments": {}}
out({"type": "item.started", "item": {**call, "status": "in_progress"}})
png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg=="
out({"type": "item.completed", "item": {**call, "status": "completed", "result": {"content": [{"type": "image", "data": png}]}}})
said = [args[1] == "resume" and args[2], args[args.index("--model") + 1], "notes.txt" in prompt, images == [b"\x89PNG"]]
out({"type": "item.completed", "item": {"id": "item_2", "type": "agent_message", "text": json.dumps(said)}})
out({"type": "turn.completed", "usage": {}})
"##).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    unsafe { std::env::set_var("MARKER_CODEX", &script) };
    let png = image::RgbaImage::new(1, 1);
    let mut bytes = std::io::Cursor::new(vec![]);
    png.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    cx.update(|_, app| {
        ws.update(app, |ws, cx| {
            ws.with_tab(cx, |t, _| {
                let c = t.chat_mut();
                c.provider = crate::agent::Provider::Codex;
                c.model = "gpt-6-luna".into();
                for (name, b) in [("notes.txt", &b"hi"[..]), ("a.png", bytes.get_ref())] {
                    c.attachments
                        .push(crate::agent::Attachment::new(name, b).unwrap());
                }
            })
        })
    });
    let said = codex_turn(&ws, cx, "Look");
    assert_eq!(
        said,
        [
            "Look",
            "notes.txt",
            "a.png",
            "get screenshot",
            r#"[false, "gpt-6-luna", true, true]"#
        ]
    );
    assert!(cx.update(|_, app| ws.read(app).agent.has_shot(0, 3)));
    let said = codex_turn(&ws, cx, "Again");
    assert_eq!(
        said.last().unwrap(),
        r#"["t1", "gpt-6-luna", false, false]"#,
        "the chat is resumed"
    );
    // One error row, and none for the retry before it.
    let said = codex_turn(&ws, cx, "fail");
    unsafe { std::env::remove_var("MARKER_CODEX") };
    assert_eq!(
        said[said.len() - 2..],
        ["fail", "You have hit your usage limit."]
    );
}

#[gpui_kit::test]
fn ctrl_zoom_scales_the_canvas_under_the_pointer_and_the_app_elsewhere(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-zoom");
    let zoom = |cx: &mut VisualTestContext| tab(&ws, cx, |t| t.cam.unwrap().zoom);
    // Pointer over the canvas: Ctrl +/-/0 zoom the canvas.
    let r = cx.update(|_, app| ws.read(app).canvas.rect());
    cx.simulate_mouse_move(
        point(px(r.center().x), px(r.center().y)),
        None,
        Modifiers::default(),
    );
    let z0 = zoom(cx);
    cx.simulate_keystrokes("ctrl-=");
    assert!((zoom(cx) - z0 * 1.25).abs() < 1e-4);
    cx.simulate_keystrokes("ctrl--");
    assert!((zoom(cx) - z0).abs() < 1e-4);
    cx.simulate_keystrokes("ctrl-0");
    assert!((zoom(cx) - 1.0).abs() < 1e-4);
    // Pointer over a panel: they zoom the whole app instead.
    cx.simulate_mouse_move(
        point(px(r.min.x - 100.0), px(r.center().y)),
        None,
        Modifiers::default(),
    );
    let app0 = gpui_linux::ui_zoom();
    cx.simulate_keystrokes("ctrl-=");
    assert!(
        (gpui_linux::ui_zoom() - app0 * 1.1).abs() < 1e-4,
        "app zoom"
    );
    assert!((zoom(cx) - 1.0).abs() < 1e-4, "canvas untouched");
    cx.simulate_keystrokes("ctrl-0");
    assert_eq!(gpui_linux::ui_zoom(), super::DEFAULT_ZOOM);
}

#[gpui_kit::test]
fn a_comment_left_on_a_layer_follows_it(cx: &mut TestAppContext) {
    let (ws, cx, _g, _rt) = open(cx, "gpui-comment-node");
    cx.update(|_, app| ws.update(app, |ws, cx| ws.with_tab(cx, |t, _| t.tool = Tool::Comment)));
    // The first artboard's centre, on screen.
    let (id, at) = tab(&ws, cx, |t| {
        let id = t
            .layout
            .items
            .iter()
            .find(|i| t.is_root(&i.id))
            .unwrap()
            .id
            .clone();
        let c = t
            .screen_cam
            .unwrap()
            .pos(t.layout.rect(&id).unwrap().center());
        (id, c)
    });
    let p = point(px(at.x), px(at.y));
    click(cx, p, Modifiers::default(), 1);
    cx.simulate_input("On the card");
    cx.simulate_keystrokes("enter");
    frame(cx);
    let c = tab(&ws, cx, |t| {
        t.doc["comments"]
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap()
            .clone()
    });
    assert!(c["node"].is_string(), "left on a layer: {c}");
    let before = tab(&ws, cx, |t| comments::open_on_page(t)[0].1);
    // Move the artboard 100 to the right: the pin goes with it.
    let left = tab(&ws, cx, |t| {
        canvas::styles(&t.doc, &id)
            .get("left")
            .and_then(canvas::num)
            .unwrap_or(0.0)
    });
    cx.update(|_, app| {
        ws.update(app, |ws, cx| {
            ws.with_tab(cx, |t, s| {
                t.commit(s, vec![serde_json::json!({ "type": "add", "path": format!("/nodes/{id}/styles/left"), "value": left + 100.0 })])
            })
        })
    });
    frame(cx);
    let after = tab(&ws, cx, |t| comments::open_on_page(t)[0].1);
    assert!(
        (after.x - before.x - 100.0).abs() < 0.5 && (after.y - before.y).abs() < 0.5,
        "{before:?} -> {after:?}"
    );
}
