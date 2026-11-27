import math, zipfile, wave, struct, io
import numpy as np
from PIL import Image, ImageDraw, ImageFilter

BPM = 140.0
BEAT = 60000.0 / BPM

# ---- audio: 34 s, soft pad + a click on every beat, 44.1 kHz mono
sr = 44100
dur = 34.0
n = int(sr * dur)
t = np.arange(n) / sr
sig = 0.10 * np.sin(2 * np.pi * 220 * t) + 0.06 * np.sin(2 * np.pi * 329.6 * t) * (0.6 + 0.4 * np.sin(2 * np.pi * 0.25 * t))
beat_s = BEAT / 1000.0
for k in range(int(dur / beat_s)):
    i0 = int(k * beat_s * sr)
    m = min(int(0.08 * sr), n - i0)
    if m <= 0:
        break
    tt = np.arange(m) / sr
    f = 880 if k % 4 == 0 else 660
    sig[i0:i0 + m] += 0.35 * np.sin(2 * np.pi * f * tt) * np.exp(-tt / 0.02)
sig = np.clip(sig, -1, 1)
pcm = (sig * 32767).astype('<i2').tobytes()
wbuf = io.BytesIO()
with wave.open(wbuf, 'wb') as w:
    w.setnchannels(1); w.setsampwidth(2); w.setframerate(sr); w.writeframes(pcm)

# ---- background
img = Image.new('RGB', (1280, 720))
d = ImageDraw.Draw(img)
for y in range(720):
    c = (int(40 + 90 * y / 720), int(30 + 40 * y / 720), int(110 - 40 * y / 720))
    d.line([(0, y), (1280, y)], fill=c)
for k in range(14):
    cx = 100 + k * 90; cy = 120 + (k * 137) % 480; r = 30 + (k * 53) % 90
    d.ellipse([cx - r, cy - r, cx + r, cy + r], fill=(255, 120 + k * 8, 190 - k * 6))
img = img.filter(ImageFilter.GaussianBlur(6))
bg = io.BytesIO(); img.save(bg, 'JPEG', quality=85)

def header(version, hp, cs, od, ar):
    return f"""osu file format v14

[General]
AudioFilename: audio.wav
AudioLeadIn: 0
PreviewTime: 2000
Countdown: 0
SampleSet: Normal
Mode: 0

[Metadata]
Title:Test Song
TitleUnicode:Test Song
Artist:Synthetic Artist
ArtistUnicode:Synthetic Artist
Creator:Claude
Version:{version}
Source:
Tags:test sample

[Difficulty]
HPDrainRate:{hp}
CircleSize:{cs}
OverallDifficulty:{od}
ApproachRate:{ar}
SliderMultiplier:1.4
SliderTickRate:1

[Events]
0,0,"bg.jpg",0,0
2,10000,13000

[TimingPoints]
0,{BEAT:.6f},4,2,0,70,1,0
16000,-80,4,2,0,70,0,0

[Colours]
Combo1 : 255,170,0
Combo2 : 120,220,90
Combo3 : 70,150,255
Combo4 : 240,70,120

[HitObjects]
"""

def objects(density):
    out = []
    t0 = 2000.0
    step = BEAT / density
    i = 0
    cur = t0
    combo = 0
    while cur < 26000:
        ang = i * 0.9
        x = int(256 + 180 * math.cos(ang) * (0.6 + 0.4 * math.sin(i * 0.31)))
        y = int(192 + 130 * math.sin(ang * 1.3))
        x = max(30, min(480, x)); y = max(30, min(350, y))
        nc = 4 if (i % 4 == 0) else 0
        kind = i % 7
        if kind == 3:
            # linear slider with one repeat
            x2 = max(30, min(480, x + 160 if x < 250 else x - 160))
            out.append(f"{x},{y},{int(cur)},{2 + (4 if nc else 0)},0,L|{x2}:{y},2,160,2|0,0:0|0:0,0:0:0:0:")
            cur += 160 / 140.0 * BEAT * 2 + step
        elif kind == 5:
            # perfect-circle slider
            x2 = max(30, min(480, x + 100)); y2 = max(30, min(350, y - 90))
            x3 = max(30, min(480, x + 190)); y3 = max(30, min(350, y + 10))
            out.append(f"{x},{y},{int(cur)},{2 + (4 if nc else 0)},0,P|{x2}:{y2}|{x3}:{y3},1,300,2|0,0:0|0:0,0:0:0:0:")
            cur += 300 / 140.0 * BEAT + step
        elif kind == 6 and density >= 2:
            # bezier slider
            x2 = max(30, min(480, x + 120)); y2 = max(30, min(350, y + 120))
            x3 = max(30, min(480, x - 60)); y3 = max(30, min(350, y + 150))
            out.append(f"{x},{y},{int(cur)},{2 + (4 if nc else 0)},0,B|{x2}:{y2}|{x3}:{y3},1,260,2|0,0:0|0:0,0:0:0:0:")
            cur += 260 / 140.0 * BEAT + step
        else:
            out.append(f"{x},{y},{int(cur)},{1 + (4 if nc else 0)},0,0:0:0:0:")
            cur += step
        i += 1
    # spinner
    out.append(f"256,192,{int(cur + 600)},12,0,{int(cur + 600 + 3500)},0:0:0:0:")
    return "\n".join(out) + "\n"

def build(path):
    with zipfile.ZipFile(path, 'w', zipfile.ZIP_DEFLATED) as z:
        z.writestr('audio.wav', wbuf.getvalue())
        z.writestr('bg.jpg', bg.getvalue())
        z.writestr('Synthetic Artist - Test Song (Claude) [Easy].osu', header('Easy', 3, 3.5, 4, 5) + objects(1))
        z.writestr('Synthetic Artist - Test Song (Claude) [Insane].osu', header('Insane', 6, 4, 8, 9) + objects(2))

build('synthetic-test-map.osz')
print('ok')
