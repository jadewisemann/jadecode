#!/usr/bin/env python3
"""랜딩 페이지(site/)가 쓰는 이미지를 스크린샷에서 만든다.

사용: tools/site-assets.py [스크린샷 폴더] [확대 조각 폴더] [출력 폴더]
      tools/site-assets.py docs/screenshots/latest docs/screenshots/zoom site/assets

- 화면 스크린샷은 WebP(품질 90)로 줄여 담는다. 2배 픽셀을 그대로 둬서 Retina에서도 선명하다.
- 확대 조각은 투명 모서리를 유지하도록 WebP(무손실 아님, 알파 포함)로 담는다.
"""
import glob
import os
import sys

from PIL import Image


def main() -> int:
    shots = sys.argv[1] if len(sys.argv) > 1 else "docs/screenshots/latest"
    zoom = sys.argv[2] if len(sys.argv) > 2 else "docs/screenshots/zoom"
    out = sys.argv[3] if len(sys.argv) > 3 else "site/assets"
    os.makedirs(os.path.join(out, "screens"), exist_ok=True)
    os.makedirs(os.path.join(out, "zoom"), exist_ok=True)
    total = 0
    for src, sub in ((shots, "screens"), (zoom, "zoom")):
        for p in sorted(glob.glob(os.path.join(src, "*.png"))):
            name = os.path.splitext(os.path.basename(p))[0]
            dst = os.path.join(out, sub, name + ".webp")
            Image.open(p).save(dst, "WEBP", quality=90, method=6)
            total += os.path.getsize(dst)
            print(dst)
    print(f"합계 {total / 1024:.0f} KB")
    return 0


if __name__ == "__main__":
    sys.exit(main())
