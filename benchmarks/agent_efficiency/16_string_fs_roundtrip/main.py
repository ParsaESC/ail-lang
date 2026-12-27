import os
p = "/tmp/py_bench16.txt"
s = "hello " + "owned " + "ail_string!!"
with open(p, "w", encoding="utf-8") as f:
    f.write(s)
with open(p, "r", encoding="utf-8") as f:
    got = f.read()
os.remove(p)
print(f"len={len(got)} eq={1 if got == s else 0}")
