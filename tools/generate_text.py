from PIL import Image, ImageDraw, ImageFont
from pathlib import Path
import struct
SCALE = 3  # Keep in sync with src/ui.rs.
items = {
 'header': ('OS Flash Utility', 21, True),
 'title': ('OS Flash Utility', 42, True),
 'subtitle': ('Install or Backup Operating System', 21, False),
 'create-source': ('Select Source Disk', 19, False),
 'create-configure': ('Configure Image', 19, False),
 'create-verify': ('Create and Verify', 19, False),
 'step1': ('Select image', 19, True),
 'step2': ('Flash system', 19, False),
 'choose': ('Choose disk to flash', 19, False),
 'flash': ('Flash', 19, False),
 'three': ('3', 19, True),
 'disklabel': ('Choose disk to flash', 17, True),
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

# Fixed-width ASCII glyphs for device names in the inline dropdown.
font = ImageFont.truetype('C:/Windows/Fonts/consola.ttf', 17 * SCALE)
cw, ch = 11 * SCALE, 23 * SCALE
atlas = Image.new('L', (cw, ch * 95))
for i in range(95):
 ImageDraw.Draw(atlas).text((0, i*ch + 17*SCALE), chr(i+32), font=font, fill=255, anchor='ls')
Path('assets/ascii.alpha').write_bytes(struct.pack('<HH', cw, ch)+atlas.tobytes())

items_extra = {
 'validate': ('Validate', 19, False),
 'four': ('4', 19, True),
 'iot': ('Windows 11 IoT Enterprise', 25, True),
 'targetbutton': ('Select Target Disk', 20, True),
 'validatebutton': ('Validate', 20, True),
 'imagelabel': ('Selected image', 17, True),
 'diskselectedlabel': ('Selected target disk', 17, True),
}
for name, (text, size, bold) in items_extra.items():
 font = ImageFont.truetype('C:/Windows/Fonts/' + ('segoeuib.ttf' if bold else 'segoeui.ttf'), size * SCALE)
 box = font.getbbox(text)
 im = Image.new('L', (box[2]-box[0]+2, box[3]-box[1]+2))
 ImageDraw.Draw(im).text((1-box[0], 1-box[1]), text, fill=255, font=font)
 Path('assets', name+'.alpha').write_bytes(struct.pack('<HH', *im.size)+im.tobytes())
