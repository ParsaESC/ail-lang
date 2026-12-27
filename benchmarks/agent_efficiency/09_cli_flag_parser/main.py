def parse_port(flag, val):
    return val if flag == "--port" and 0 < val < 65536 else 3000
print(parse_port("--port", 8080))
