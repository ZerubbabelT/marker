mod agent;
mod app;
mod canvas;
mod doc;
mod draw;
mod editor;
mod geom;
mod host;
mod html;
mod mcp;
mod render;
mod server;
mod tailwind;
mod text;

fn main() {
    app::cursor::install();
    server::sweep_unused();
    let app = server::App::default();
    server::refresh_hosted(&app);
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let addr = std::env::var("ADDR").unwrap_or_else(|_| "127.0.0.1:29980".into());
    rt.spawn(server::serve(app.clone(), addr.clone()));
    let share_port = addr
        .parse::<std::net::SocketAddr>()
        .map_or(29981, |a| a.port().saturating_add(1));
    rt.spawn(server::serve_shared(app.clone(), share_port));
    // Headless: just the sync + MCP server.
    if std::env::args().any(|a| a == "--server") {
        rt.block_on(std::future::pending::<()>());
    }
    app::run(app, rt.handle().clone(), addr);
}
