//! One-off probe: is the RENDER extension present, and does the pixmap format exist?
fn main() {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::render::ConnectionExt as _;
    let (conn, screen) = x11rb::connect(None).expect("connect");
    let root_depth = conn.setup().roots[screen].root_depth;
    println!("root_depth: {root_depth}");
    match conn.render_query_pict_formats().expect("request").reply() {
        Ok(reply) => {
            println!("pict formats: {}", reply.formats.len());
            let direct = reply
                .formats
                .iter()
                .filter(|f| f.depth == root_depth)
                .count();
            println!("direct at depth {root_depth}: {direct}");
        }
        Err(error) => println!("query error: {error}"),
    }
}
