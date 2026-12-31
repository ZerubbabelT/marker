mod agent;
mod app;
mod canvas;
mod check;
mod code;
mod doc;
mod draw;
mod editor;
mod files;
mod fonts;
mod geom;
mod grid;
mod host;
mod html;
mod images;
mod mcp;
mod render;
mod rich;
mod server;
mod tailwind;
mod text;

fn main() {
    app::cursor::install();
    server::sweep_unused();
    // Reading the installed fonts takes a moment: have them by the time a file needs one.
    std::thread::spawn(fonts::families);
    let app = server::App::default();
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let addr = std::env::var("ADDR").unwrap_or_else(|_| "127.0.0.1:29980".into());
    rt.spawn(server::serve(app.clone(), addr));
    // Headless: just the MCP server.
    if std::env::args().any(|a| a == "--server") {
        rt.block_on(std::future::pending::<()>());
    }
    app::run(app, rt.handle().clone());
}
