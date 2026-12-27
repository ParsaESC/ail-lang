from dataclasses import dataclass
@dataclass
class Idle: pass
@dataclass
class Running: n: int
@dataclass
class Done: n: int
def step(s):
    if isinstance(s, Idle): return 0
    if isinstance(s, Running): return s.n * 2
    return s.n
print(step(Running(21)))
