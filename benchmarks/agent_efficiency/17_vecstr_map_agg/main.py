lines = "INFO\nERROR\nINFO\nERROR\nINFO\n".splitlines()
m = {}
for k in lines:
    m[k] = m.get(k, 0) + 1
print(f"lines={len(lines)} info={m['INFO']} err={m['ERROR']}")
