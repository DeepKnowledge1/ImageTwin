"""Generate deterministic BMPs in a new directory for scanner benchmarks."""
import argparse
from pathlib import Path
import random
import struct


def bmp(seed: int) -> bytes:
    side = 32
    rng = random.Random(seed)
    background = [(rng.randrange(256), rng.randrange(256), rng.randrange(256)) for _ in range(16)]
    pixels = b"".join(
        bytes(background[(y // 8) * 4 + x]) * 8
        for y in range(side)
        for x in range(4)
    )
    return (
        struct.pack("<2sIHHI", b"BM", 54 + len(pixels), 0, 0, 54)
        + struct.pack("<IiiHHIIiiII", 40, side, side, 1, 24, 0, len(pixels), 0, 0, 0, 0)
        + pixels
    )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("count", type=int, choices=(1000, 10000, 100000, 1000000))
    args = parser.parse_args()
    args.directory.mkdir(parents=True, exist_ok=False)
    for start in range(0, args.count, 1000):
        shard = args.directory / str(start // 1000)
        shard.mkdir()
        for i in range(start, min(start + 1000, args.count)):
            seed = i - 1 if i % 20 == 1 else i
            (shard / f"{i}.bmp").write_bytes(bmp(seed))


if __name__ == "__main__":
    main()
