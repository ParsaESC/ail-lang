def backoff_ms(base_ms, attempt, max_ms):
    return min(max_ms, base_ms * (1 << attempt))
print(backoff_ms(100, 4, 5000))
