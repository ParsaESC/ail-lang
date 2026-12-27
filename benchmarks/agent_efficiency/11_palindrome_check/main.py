def is_pal_num(n):
    s = str(n)
    return 1 if s == s[::-1] else 0
print(is_pal_num(12321))
