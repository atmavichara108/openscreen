//! One-off probe: what does the per-frame cursor query cost on this X server?
fn main() {
    use std::time::Instant;
    use x11rb::protocol::xfixes::ConnectionExt as _;
    let (conn, _) = x11rb::connect(None).expect("connect");
    // The app queries XFixes 4.0 first; without it GetCursorImage is a BadRequest.
    conn.xfixes_query_version(4, 0).unwrap().reply().unwrap();
    // warm up
    for _ in 0..5 {
        let _ = conn.xfixes_get_cursor_image().unwrap().reply().unwrap();
    }
    let n = 200;
    let start = Instant::now();
    for _ in 0..n {
        let _ = conn.xfixes_get_cursor_image().unwrap().reply().unwrap();
    }
    let per = start.elapsed().as_secs_f64() * 1000.0 / n as f64;
    println!("xfixes_get_cursor_image: {per:.3} ms per call ({n} calls)");
}
