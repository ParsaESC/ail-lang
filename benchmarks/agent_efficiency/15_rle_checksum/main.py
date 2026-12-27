def fnv1a_seq(n):
    h = 2166136261
    for i in range(n):
        h = ((h ^ i) * 16777619) & 0x7fffffff
    return h
print(fnv1a_seq(64))
