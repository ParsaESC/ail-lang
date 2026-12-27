"""PyTorch XOR MLP (2->8->1, 800 epochs) benchmark counterpart for environments with torch installed."""
import time
import torch
import torch.nn as nn

X = torch.tensor([[0., 0.], [0., 1.], [1., 0.], [1., 1.]])
Y = torch.tensor([[0.], [1.], [1.], [0.]])
torch.manual_seed(1337)
model = nn.Sequential(nn.Linear(2, 8), nn.Tanh(), nn.Linear(8, 1), nn.Sigmoid())
opt = torch.optim.SGD(model.parameters(), lr=0.5)
loss_fn = nn.MSELoss()

t0 = time.perf_counter()
for _ in range(800):
    opt.zero_grad()
    loss = loss_fn(model(X), Y)
    loss.backward()
    opt.step()
dt_ms = (time.perf_counter() - t0) * 1000.0
print(f"PyTorch XOR 800 epochs: {dt_ms:.3f} ms (final loss={loss.item():.6f})")
