from PIL import Image, ImageDraw, ImageFont
from pathlib import Path
import struct
SCALE = 3  # Keep in sync with src/ui.rs.
items = {
 'header': ('OS Flash Utility', 21, True),
 'title': ('OS Flash Utility', 42, True),
 'subtitle': ('Install an operating system on this Machine.', 21, False),
 'step1': ('Select image', 19, True),
 'step2': ('Flash system', 19, False),
 'select': ('Select an OS image', 27, True),
 'hint': ('Browse for an IMG file', 19, False),
 'browse': ('Browse files', 20, True),
 'status': ('No image selected', 17, False),
 'selected': ('Image selected', 17, True),
 'target': ('Target: Internal system disk', 17, True),
 'target-selected': ('Target selected', 17, True),
 'one': ('1', 19, True),
 'two': ('2', 19, True),
}
for name, (text, size, bold) in items.items():
 font = ImageFont.truetype('C:/Windows/Fonts/' + ('segoeuib.ttf' if bold else 'segoeui.ttf'), size * SCALE)
 box = font.getbbox(text)
 im = Image.new('L', (box[2]-box[0]+2, box[3]-box[1]+2))
 ImageDraw.Draw(im).text((1-box[0], 1-box[1]), text, fill=255, font=font)
 Path('assets', name+'.alpha').write_bytes(struct.pack('<HH', *im.size)+im.tobytes())
