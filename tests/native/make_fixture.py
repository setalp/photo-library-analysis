#!/usr/bin/env python3
"""Build two fictional Takeout ZIPs  on macOS."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile
import zipfile

ROOT = "Takeout/Google Photos/"
REV = ["#d43b3e", "#2377ab"]


def render(directory, name, svg):
    source = directory / (name + ".svg")
    image = directory / (name + ".png")
    source.write_text('<svg xmlns="http://www.w3.org/2000/svg" width="1100" height="750" viewBox="0 0 1100 750">' + svg + "</svg>")
    subprocess.run(["sips", "-s", "format", "png", str(source), "--out", str(image)],
                   check=True, stdout=subprocess.DEVNULL)
    return image.read_bytes()


def court(player, spectator, sign):
    return f"""
    <rect width="1100" height="750" fill="#d0ebf6"/>
    <rect y="395" width="1100" height="355" fill="#bb8663"/>
    <path d="M0 660 L1100 555 M150 750 L520 395" stroke="white" stroke-width="8" fill="none"/>
    <rect x="35" y="42" width="485" height="82" fill="#173633"/>
    <text x="55" y="96" font-family="Helvetica" font-size="42" fill="white">{sign}</text>
    <path d="M920 425V110H828" fill="none" stroke="#58616a" stroke-width="14"/>
    <rect x="770" y="75" width="125" height="83" fill="white" stroke="#566"/>
    <ellipse cx="790" cy="158" rx="36" ry="9" fill="none" stroke="#df5f20" stroke-width="7"/>
    <path d="M760 164 L775 218 L803 218 L820 164" fill="none" stroke="white" stroke-width="5"/>
    <path d="M340 472L305 660 M375 472L422 655" stroke="#243348" stroke-width="32" stroke-linecap="round"/>
    <path d="M315 335L274 417 M388 341L440 284L479 257" fill="none" stroke="#aa795e" stroke-width="25" stroke-linecap="round"/>
    <circle cx="358" cy="274" r="49" fill="#aa795e"/>
    <path d="M309 264Q306 202 359 215Q405 208 410 262Q365 235 309 264" fill="#302925"/>
    <path d="M318 323L388 323L402 473L302 473Z" fill="{player}"/>
    <circle cx="503" cy="228" r="46" fill="#ed8536" stroke="#6b391a" stroke-width="4"/>
    <path d="M458 227H548 M504 183Q474 227 504 273 M489 184Q525 216 544 242" fill="none" stroke="#713d1f" stroke-width="4"/>
    <rect x="666" y="524" width="275" height="20" fill="#704b35"/><path d="M683 542V650 M925 542V650" stroke="#513b2a" stroke-width="13"/>
    <path d="M810 508L738 509L720 626 M832 510L772 534L785 635" stroke="#26344b" stroke-width="25" fill="none" stroke-linecap="round"/>
    <circle cx="818" cy="377" r="43" fill="#b98b6e"/>
    <path d="M777 375Q768 317 823 328Q864 329 861 378Q828 345 777 375" fill="#332925"/>
    <path d="M785 423L844 422L850 514L784 514Z" fill="{spectator}"/>
    <path d="M790 439L768 486L744 491" fill="none" stroke="#b98b6e" stroke-width="18" stroke-linecap="round"/>
    """


def sidecar(name, seconds):
    return json.dumps({"title": name, "photoTakenTime": {"timestamp": str(seconds)}})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    out = args.output
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        loc = Path(tmp)
        first = render(loc, "day1", court(*REV, "Juniper Court"))
        second = render(loc, "day2", court(*reversed(REV), "West Pavilion"))
        screen = render(loc, "ticket", """
        <rect width="1100" height="750" fill="#f9fafc"/>
        <rect width="1100" height="140" fill="#1b3a5a"/>
        <g font-family="Helvetica"><text x="60" y="96" font-size="55" fill="white">CourtBook</text>
        <text x="65" y="250" font-size="38">Forwarded booking confirmation</text>
        <text x="65" y="350" font-size="36">Tennis court reserved for 25 April</text>
        <text x="65" y="445" font-size="32">Venue: Eastside Sports Hall</text></g>""")
        folder = ROOT + "Photos from 2025/"
        with zipfile.ZipFile(out / "takeout-001.zip", "w", zipfile.ZIP_DEFLATED) as part:
            part.writestr(folder + "day1.png", first)
            part.writestr(folder + "ticket.png", screen)
            part.writestr(folder + "ticket.png.json", sidecar("ticket.png", 1745316000))
        with zipfile.ZipFile(out / "takeout-002.zip", "w", zipfile.ZIP_DEFLATED) as part:
            part.writestr(folder + "day1.png.supplemental-metadata.json", sidecar("day1.png", 1743854400))
            part.writestr(ROOT + "Sports/day1.png", first)
            part.writestr(folder + "day2.png", second)
            part.writestr(folder + "day2.png.json", sidecar("day2.png", 1744459200))
    print(f"{out}: 3 fictional unique stills, 1 duplicate, 3 dated captures.")



if __name__ == "__main__":
    main()
