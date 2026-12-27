def inc_clamped(val, delta, cap):
    assert 0 <= val <= cap
    nxt = max(0, min(cap, val + delta))
    assert 0 <= nxt <= cap
    return nxt
print(inc_clamped(4, 3, 10))
