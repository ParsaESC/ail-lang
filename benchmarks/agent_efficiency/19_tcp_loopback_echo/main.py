import socket
srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
srv.bind(("127.0.0.1", 0))
srv.listen(1)
port = srv.getsockname()[1]
cli = socket.create_connection(("127.0.0.1", port), timeout=2)
peer, _ = srv.accept()
cli.sendall(b"ping_ail")
got = peer.recv(128)
peer.sendall(got)
rep = cli.recv(128).decode("utf-8")
peer.close(); cli.close(); srv.close()
print(f"echo={rep}")
