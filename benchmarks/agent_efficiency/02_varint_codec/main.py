def varint_roundtrip(val):
    b0 = (val & 127) | 128
    b1 = (val >> 7) & 127
    return (b0 & 127) | (b1 << 7)
print(varint_roundtrip(300))
