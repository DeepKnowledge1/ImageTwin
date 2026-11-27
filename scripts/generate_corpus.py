"""Generate deterministic BMPs in a new directory for scanner benchmarks."""
import argparse
from pathlib import Path
import os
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
    parser.add_argument("--photos", type=Path, help="cycle JPEGs from this directory using hard links")
    args = parser.parse_args()
    photos = sorted(args.photos.glob("*.jpg")) if args.photos else []
    if args.photos and not photos:
        parser.error("--photos requires a directory containing JPEGs")
    args.directory.mkdir(parents=True, exist_ok=False)
    for start in range(0, args.count, 1000):
        shard = args.directory / str(start // 1000)
        shard.mkdir()
        for i in range(start, min(start + 1000, args.count)):
            if photos:
                os.link(photos[i % len(photos)], shard / f"{i}.jpg")
            else:
                seed = i - 1 if i % 20 == 1 else i
                (shard / f"{i}.bmp").write_bytes(bmp(seed))


if __name__ == "__main__":
    main()
