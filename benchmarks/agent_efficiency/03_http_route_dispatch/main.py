def dispatch(method, path):
    if method == "GET" and path in ("/health", "/metrics"): return 200
    if method == "POST" and path == "/users": return 201
    return 404
print(dispatch("GET", "/health"))
