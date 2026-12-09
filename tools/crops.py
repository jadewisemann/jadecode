#!/usr/bin/env python3
"""스크린샷에서 요소를 확대한 조각을 잘라 낸다(README·랜딩 페이지용).

사용: tools/crops.py [스크린샷 폴더] [출력 폴더]
      tools/crops.py docs/screenshots/latest docs/screenshots/zoom

- 좌표는 1440x900 창의 논리 픽셀(포인트)이다. 실제 배율은 이미지 너비로 계산하므로
  2배(2880px)든 1배든 같은 표가 맞는다. 창 크기를 바꾸면 이 표도 고쳐야 한다.
- 모서리를 둥글게 깎아 투명 PNG로 저장한다.
"""
import os
import sys

from PIL import Image, ImageDraw

BASE_W = 1440

# 이름: (원본, x, y, w, h, 설명)
CROPS = {
    "kanban": ("04-board", 245, 72, 1000, 225, "수집 · 단계 열 칸반"),
    "card": ("05-card-thread", 1005, 62, 435, 215, "카드 머리: 상태 배지 · 단계 진행 · 봇"),
    "gate": ("16-card-gate", 1005, 62, 435, 335, "단계 종료 조건 점검표와 승인 단추"),
    "pr": ("19-card-pr", 1005, 62, 435, 165, "카드 PR 번호와 체크 알약(누르면 브라우저)"),
    "pr-confirm": ("20-pr-confirm", 1005, 185, 435, 180, "PR 단추: 카드 제목을 채운 확인 줄"),
    "approval": ("05-card-thread", 1010, 480, 430, 345, "대화 안의 권한 요청과 질문"),
    "diff": ("06-card-changes", 919, 363, 506, 372, "구문 강조된 hunk와 보내기 전 줄 코멘트"),
    "review": ("18-card-review", 668, 274, 772, 626, "변경사항: 파일 목록 · hunk · 줄 코멘트 · 워커에게 보내기"),
    "orchestrator": ("01-orchestrator", 520, 140, 670, 355, "오케스트레이터가 만든 카드와 요약"),
    "inbox": ("03-inbox", 250, 80, 790, 380, "확인 요청: A 승인 · D 거절"),
    "palette": ("09-palette", 421, 111, 598, 468, "명령 팔레트 ⌘K"),
    "quick-ask": ("02-quick-ask", 401, 111, 638, 173, "어디서든 ⌘J로 일 맡기기"),
    "bots": ("12-settings-agents", 255, 485, 815, 385, "봇: 오케스트레이터 · 리서처 · 리뷰어 · 워커"),
}

RADIUS = 14  # 논리 픽셀


def rounded(img: Image.Image, r: int) -> Image.Image:
    img = img.convert("RGBA")
    mask = Image.new("L", img.size, 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, img.size[0] - 1, img.size[1] - 1), r, fill=255)
    img.putalpha(mask)
    return img


def main() -> int:
    src = sys.argv[1] if len(sys.argv) > 1 else "docs/screenshots/latest"
    out = sys.argv[2] if len(sys.argv) > 2 else "docs/screenshots/zoom"
    os.makedirs(out, exist_ok=True)
    for name, (shot, x, y, w, h, _desc) in CROPS.items():
        path = os.path.join(src, shot + ".png")
        if not os.path.exists(path):
            print("없음:", path, file=sys.stderr)
            continue
        img = Image.open(path)
        s = img.size[0] / BASE_W
        box = tuple(round(v * s) for v in (x, y, x + w, y + h))
        piece = rounded(img.crop(box), round(RADIUS * s))
        dst = os.path.join(out, f"{name}.png")
        piece.save(dst, optimize=True)
        print(dst, piece.size)
    return 0


if __name__ == "__main__":
    sys.exit(main())
