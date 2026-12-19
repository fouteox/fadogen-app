use tiny_http::{Response, Server};

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let server = Server::http("0.0.0.0:8080")?;
    for request in server.incoming_requests() {
        if let Err(error) = request.respond(Response::from_string("Hello, Rust!\n")) {
            eprintln!("{error}");
        }
    }
    Ok(())
}
