"""Run blender -b tools/armor/Armory.blend --python tools/armor/bake.py
Emit fixed, 16-byte-aligned GE vertex streams. Body pieces are overlays in the
Cyborg bind pose, so the stock skinned mesh still owns the flexible joints.
"""
import bpy
import math
from pathlib import Path
import struct
import sys

tools = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(tools))
from bake_helmets import pack_lit_verts, HELMET_EXTENT

families = ['Mark VI', 'CQB', 'EVA', 'EOD', 'Scout', 'Hayabusa', 'Recon']
pads = families + ['Security']
slots = [('Helmet', ['EOD', 'Hayabusa', 'Rogue']), ('Left', pads), ('Right', pads),
         ('Chest', families + ['Katana', 'Bungie'])]
# Four ranges per part (primary + trim, secondary, detail, visor).
buf = bytearray(28 * 32)
idx = 0
for slot, names in slots:
    for name in names:
        obj = bpy.data.objects[slot + ' - ' + name]
        obj.hide_set(False)
        head = slot == 'Helmet'
        chest = slot == 'Chest'
        target = 550 if head else 142
        if chest:
            # Each slot owns only its accessory. Never bake the torso into a slot.
            assert obj.get('attachment_only'), name
            target = {'Katana': 260, 'Bungie': 280}.get(name, 140)
            if name not in ('Katana', 'Bungie'):
                # Front fittings must stay within the stock breastplate.
                assert all(abs(v.co.x) < .31 and -.48 < v.co.y < -.04
                           and .68 < v.co.z < 1.06 for v in obj.data.vertices), name
            elif name == 'Katana':
                assert all(v.co.y > 0 for v in obj.data.vertices), name
        obj.data.calc_loop_triangles()
        mod = obj.modifiers.new('Handheld', 'DECIMATE')
        mod.ratio = min(1, target / len(obj.data.loop_triangles))
        mod.use_collapse_triangulate = True
        deps = bpy.context.evaluated_depsgraph_get()
        mesh = obj.evaluated_get(deps).data
        mesh.calc_loop_triangles()
        ranges = [[], [], [], []]
        for tri in mesh.loop_triangles:
            mat = mesh.materials[tri.material_index].name
            channel = {'02 Secondary':1, '03 Detail':2, 'Gold optical coating':3,
                       'Machined alloy':2, 'Flame amber':2, 'Flame core':2}.get(mat, 0)
            # GE front faces wind clockwise. Keep normals outward.
            for vertex, loop in reversed(list(zip(tri.vertices, tri.loops))):
                x,y,z = mesh.vertices[vertex].co
                a,b,c = mesh.corner_normals[loop].vector
                uv = (.5 + .42*math.sin(x*8), .24 + .19*math.sin(z*6))
                if channel == 3:
                    uv = (.5 + x*.77, max(.02,min(.98,.5 + (z-1.525)*1.64)))
                elif mat in ('Flexible seal', 'Graphite', 'Lacquer'):
                    uv = (.22, .75)
                elif mat == 'Status diode':
                    uv = (.75, .75)
                if head:
                    pos = ((z-1.515)*.168+.0365, -y*.168+.0115, x*.168)
                    norm = (c,-b,a)
                else:
                    # Attach to the stock torso and upper arms. Store bind
                    # space relative to z=.54, in a .285-unit half cube.
                    px = -y*.196 + (.018 if y<0 else -.025) if chest else -y*.19-.009
                    py = x*(.171 if chest else .182)
                    pz = (.548 if chest else .558) + (z-.925)*.18
                    if not chest:
                        # Contract about each deltoid, drawing the outer edge
                        # inward more than the top so the stock joint stays covered.
                        px = -.009 + (px + .009)*.78
                        py = math.copysign(.116 + (abs(py)-.135)*.68, py)
                        pz = .557 + (pz-.557)*.77
                        a,b,c = a/.68, b/.78, c/.77
                        length = math.sqrt(a*a+b*b+c*c) or 1
                        a,b,c = a/length, b/length, c/length
                    pos = tuple(t*HELMET_EXTENT/.285 for t in (px,py,pz-.54))
                    norm = (-b,a,c)
                assert max(map(abs,pos)) < HELMET_EXTENT, (name,pos)
                ranges[channel].append((pos, uv, norm))
        assert sum(map(len,ranges)) and (not head or ranges[3])
        for i, verts in enumerate(ranges):
            struct.pack_into('<II',buf,idx*32+i*8,len(buf),len(verts))
            buf.extend(pack_lit_verts(verts))
        print(slot,name,[len(r)//3 for r in ranges])
        idx += 1
assert idx == 28 and len(buf) < 400*1024
(tools.parent/'crates/halo-psp/assets/armor.bin').write_bytes(buf)
print(len(buf),'bytes')
