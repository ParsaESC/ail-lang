x = [2.0, -1.0]
w = [0.5, 0.25]
y = 1.0
pred = x[0] * w[0] + x[1] * w[1]
dpred = 2.0 * (pred - y)
gw0, gw1 = dpred * x[0], dpred * x[1]
ok = 1 if abs(gw0 - (-1.0)) < 1e-4 and abs(gw1 - 0.5) < 1e-4 else 0
print(f"grad_ok={ok}")
