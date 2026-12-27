use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
fn main() {
    let srv = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = srv.local_addr().unwrap().port();
    let mut cli = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let (mut peer, _) = srv.accept().unwrap();
    cli.write_all(b"ping_ail").unwrap();
    let mut b1 = [0u8; 8];
    peer.read_exact(&mut b1).unwrap();
    peer.write_all(&b1).unwrap();
    let mut b2 = [0u8; 8];
    cli.read_exact(&mut b2).unwrap();
    println!("echo={}", std::str::from_utf8(&b2).unwrap());
}
