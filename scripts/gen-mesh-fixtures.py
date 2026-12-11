#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
#
# Regenerates the small hand-specified glTF fixtures in tests/fixtures/mesh.
# Geometry is chosen so expected triangle counts and bounds are obvious:
#   triangle.gltf  1 triangle (0,0,0) (1,0,0) (0,1,0), external .bin
#   triangle.glb   the same triangle, binary container
#   scene.gltf     unit cube (12 tris) instanced twice: once at the origin,
#                  once as a child scaled x2 under a parent translated +10 x
#   strip.gltf     4-vertex triangle strip (2 tris) in a base64 data: URI
#   missing_bin.gltf  references a .bin that does not exist
import base64, json, os, struct

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "tests", "fixtures", "mesh")
os.makedirs(OUT, exist_ok=True)


def f32(*v):
    return struct.pack("<%df" % len(v), *v)


def asset():
    return {"version": "2.0"}


def write(name, data):
    with open(os.path.join(OUT, name), "wb" if isinstance(data, bytes) else "w") as f:
        f.write(data)


def positions_accessor(buf_view, count, mn, mx):
    return {"bufferView": buf_view, "componentType": 5126, "count": count,
            "type": "VEC3", "min": mn, "max": mx}


# --- triangle ---
tri_pos = f32(0, 0, 0, 1, 0, 0, 0, 1, 0)
tri_idx = struct.pack("<3H", 0, 1, 2) + b"\0\0"
tri_bin = tri_pos + tri_idx


def triangle_doc(uri):
    buf = {"byteLength": len(tri_bin)}
    if uri:
        buf["uri"] = uri
    return {
        "asset": asset(),
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1}]}],
        "buffers": [buf],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 36},
            {"buffer": 0, "byteOffset": 36, "byteLength": 6},
        ],
        "accessors": [
            positions_accessor(0, 3, [0, 0, 0], [1, 1, 0]),
            {"bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR"},
        ],
    }


write("triangle.bin", tri_bin)
write("triangle.gltf", json.dumps(triangle_doc("triangle.bin"), indent=1))


def glb(doc, binary):
    js = json.dumps(doc).encode()
    js += b" " * (-len(js) % 4)
    binary += b"\0" * (-len(binary) % 4)
    total = 12 + 8 + len(js) + 8 + len(binary)
    return (struct.pack("<III", 0x46546C67, 2, total)
            + struct.pack("<II", len(js), 0x4E4F534A) + js
            + struct.pack("<II", len(binary), 0x004E4942) + binary)


write("triangle.glb", glb(triangle_doc(None), tri_bin))

# --- cube scene ---
verts = [(x, y, z) for z in (0, 1) for y in (0, 1) for x in (0, 1)]
# vertex index = x + 2*y + 4*z
quads = [(0, 2, 3, 1), (4, 5, 7, 6), (0, 1, 5, 4), (2, 6, 7, 3), (0, 4, 6, 2), (1, 3, 7, 5)]
idx = []
for a, b, c, d in quads:
    idx += [a, b, c, a, c, d]
cube_pos = f32(*[c for v in verts for c in v])
cube_idx = struct.pack("<%dH" % len(idx), *idx)
cube_bin = cube_pos + cube_idx
assert len(cube_pos) == 96 and len(idx) == 36
write("cube.bin", cube_bin)
scene = {
    "asset": asset(),
    "scene": 0,
    "scenes": [{"nodes": [0, 2]}],
    "nodes": [
        {"translation": [10, 0, 0], "children": [1]},
        {"mesh": 0, "scale": [2, 2, 2]},
        {"mesh": 0},
    ],
    "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1}]}],
    "buffers": [{"uri": "cube.bin", "byteLength": len(cube_bin)}],
    "bufferViews": [
        {"buffer": 0, "byteOffset": 0, "byteLength": 96},
        {"buffer": 0, "byteOffset": 96, "byteLength": 72},
    ],
    "accessors": [
        positions_accessor(0, 8, [0, 0, 0], [1, 1, 1]),
        {"bufferView": 1, "componentType": 5123, "count": 36, "type": "SCALAR"},
    ],
}
write("scene.gltf", json.dumps(scene, indent=1))

# --- strip (data URI) ---
strip_bin = f32(0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 1, 0)
strip = {
    "asset": asset(),
    "scenes": [{"nodes": [0]}],
    "nodes": [{"mesh": 0}],
    "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "mode": 5}]}],
    "buffers": [{"uri": "data:application/octet-stream;base64," + base64.b64encode(strip_bin).decode(),
                 "byteLength": len(strip_bin)}],
    "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 48}],
    "accessors": [positions_accessor(0, 4, [0, 0, 0], [1, 1, 0])],
}
write("strip.gltf", json.dumps(strip, indent=1))

# --- missing external buffer ---
write("missing_bin.gltf", json.dumps(triangle_doc("nonexistent.bin"), indent=1))


# --- STEP ---
# A STEP file of one part named `name`: `solid(add, ref, pt, d, world)` adds
# its geometry and returns the solid's entity; `offsets` places the part in
# an assembly at each offset instead.
def step_file(name, solid_fn, offsets=()):
    ents = []

    def add(text):
        ents.append(text)
        return len(ents)

    def ref(i):
        return "#%d" % i

    def pt(x, y, z):
        return add("CARTESIAN_POINT('',(%r,%r,%r))" % (float(x), float(y), float(z)))

    def d(x, y, z):
        return add("DIRECTION('',(%r,%r,%r))" % (float(x), float(y), float(z)))

    app = add("APPLICATION_CONTEXT('automotive design')")
    add("APPLICATION_PROTOCOL_DEFINITION('international standard','automotive_design',2000,%s)" % ref(app))
    pctx = add("PRODUCT_CONTEXT('',%s,'mechanical')" % ref(app))
    prod = add("PRODUCT('%s','%s','',(%s))" % (name, name, ref(pctx)))
    form = add("PRODUCT_DEFINITION_FORMATION('','',%s)" % ref(prod))
    dctx = add("PRODUCT_DEFINITION_CONTEXT('part definition',%s,'design')" % ref(app))
    pdef = add("PRODUCT_DEFINITION('design','',%s,%s)" % (ref(form), ref(dctx)))
    pshape = add("PRODUCT_DEFINITION_SHAPE('','',%s)" % ref(pdef))
    lu = add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))")
    au = add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))")
    su = add("(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT())")
    unc = add("UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-07),%s,'distance_accuracy_value','')" % ref(lu))
    ctx = add("(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((%s))"
              "GLOBAL_UNIT_ASSIGNED_CONTEXT((%s,%s,%s))REPRESENTATION_CONTEXT('',''))"
              % (ref(unc), ref(lu), ref(au), ref(su)))
    origin = pt(0, 0, 0)
    zdir, xdir = d(0, 0, 1), d(1, 0, 0)
    world = add("AXIS2_PLACEMENT_3D('',%s,%s,%s)" % (ref(origin), ref(zdir), ref(xdir)))
    solid = solid_fn(add, ref, pt, d)
    rep = add("ADVANCED_BREP_SHAPE_REPRESENTATION('',(%s,%s),%s)" % (ref(world), ref(solid), ref(ctx)))
    add("SHAPE_DEFINITION_REPRESENTATION(%s,%s)" % (ref(pshape), ref(rep)))
    if offsets:
        aprod = add("PRODUCT('asm','asm','',(%s))" % ref(pctx))
        aform = add("PRODUCT_DEFINITION_FORMATION('','',%s)" % ref(aprod))
        apdef = add("PRODUCT_DEFINITION('design','',%s,%s)" % (ref(aform), ref(dctx)))
        apshape = add("PRODUCT_DEFINITION_SHAPE('','',%s)" % ref(apdef))
        places = []
        for off in offsets:
            places.append(add("AXIS2_PLACEMENT_3D('',%s,%s,%s)" % (ref(pt(*off)), ref(zdir), ref(xdir))))
        arep = add("SHAPE_REPRESENTATION('',(%s),%s)" % (",".join(ref(x) for x in places), ref(ctx)))
        add("SHAPE_DEFINITION_REPRESENTATION(%s,%s)" % (ref(apshape), ref(arep)))
        for i, place in enumerate(places):
            nauo = add("NEXT_ASSEMBLY_USAGE_OCCURRENCE('%d','','',%s,%s,$)" % (i + 1, ref(apdef), ref(pdef)))
            pds2 = add("PRODUCT_DEFINITION_SHAPE('','',%s)" % ref(nauo))
            idt = add("ITEM_DEFINED_TRANSFORMATION('','',%s,%s)" % (ref(world), ref(place)))
            rr = add("(REPRESENTATION_RELATIONSHIP('','',%s,%s)REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(%s)SHAPE_REPRESENTATION_RELATIONSHIP())" % (ref(rep), ref(arep), ref(idt)))
            add("CONTEXT_DEPENDENT_SHAPE_REPRESENTATION(%s,%s)" % (ref(rr), ref(pds2)))
    body = "\n".join("#%d=%s;" % (i + 1, t) for i, t in enumerate(ents))
    return ("ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(('%s'),'2;1');\n"
            "FILE_NAME('%s.step','2026-12-10T00:00:00',(''),(''),'','','');\n"
            "FILE_SCHEMA(('AUTOMOTIVE_DESIGN { 1 0 10303 214 1 1 1 1 }'));\nENDSEC;\nDATA;\n%s\nENDSEC;\nEND-ISO-10303-21;\n"
            % (name, name, body))


# box.step: one solid, 10 x 20 x 30 with a corner at the origin (planar
# faces, so a tessellation is exactly 12 triangles: 2 per face).
# box_assembly.step: an assembly placing that box at each of `offsets`.
def box_solid(name, dx, dy, dz):
    def solid(add, ref, pt, d):
        corners = [(x, y, z) for z in (0, dz) for y in (0, dy) for x in (0, dx)]  # idx = x + 2y + 4z
        vert = []
        for c in corners:
            vert.append(add("VERTEX_POINT('',%s)" % ref(pt(*c))))
        edges = {}

        def edge(a, b):
            lo, hi = min(a, b), max(a, b)
            if (lo, hi) not in edges:
                p, q = corners[lo], corners[hi]
                vec = (q[0] - p[0], q[1] - p[1], q[2] - p[2])
                length = max(abs(v) for v in vec)
                unit = tuple(v / length for v in vec)
                line = add("LINE('',%s,%s)" % (ref(pt(*p)),
                                               ref(add("VECTOR('',%s,%r)" % (ref(d(*unit)), float(length))))))
                edges[(lo, hi)] = add("EDGE_CURVE('',%s,%s,%s,.T.)" % (ref(vert[lo]), ref(vert[hi]), ref(line)))
            return edges[(lo, hi)], a < b

        # (outward normal, reference direction, loop of corner indices CCW seen from outside)
        faces = [
            ((0, 0, -1), (1, 0, 0), (0, 2, 3, 1)),
            ((0, 0, 1), (1, 0, 0), (4, 5, 7, 6)),
            ((0, -1, 0), (1, 0, 0), (0, 1, 5, 4)),
            ((0, 1, 0), (1, 0, 0), (2, 6, 7, 3)),
            ((-1, 0, 0), (0, 1, 0), (0, 4, 6, 2)),
            ((1, 0, 0), (0, 1, 0), (1, 3, 7, 5)),
        ]
        adv = []
        for normal, refdir, loop in faces:
            oriented = []
            for i in range(4):
                e, fwd = edge(loop[i], loop[(i + 1) % 4])
                oriented.append(add("ORIENTED_EDGE('',*,*,%s,%s)" % (ref(e), ".T." if fwd else ".F.")))
            el = add("EDGE_LOOP('',(%s))" % ",".join(ref(o) for o in oriented))
            fb = add("FACE_OUTER_BOUND('',%s,.T.)" % ref(el))
            place = add("AXIS2_PLACEMENT_3D('',%s,%s,%s)" % (ref(pt(*corners[loop[0]])), ref(d(*normal)), ref(d(*refdir))))
            plane = add("PLANE('',%s)" % ref(place))
            adv.append(add("ADVANCED_FACE('',(%s),%s,.T.)" % (ref(fb), ref(plane))))
        shell = add("CLOSED_SHELL('',(%s))" % ",".join(ref(a) for a in adv))
        return add("MANIFOLD_SOLID_BREP('%s',%s)" % (name, ref(shell)))
    return solid


# rod.step: a round rod, radius 1 and 40 long up the z axis: thin enough
# that the facets' angle, not their distance from the surface, sets how
# many sides its tessellation has.
def rod_solid(name, r, h):
    def solid(add, ref, pt, d):
        zdir, xdir = d(0, 0, 1), d(1, 0, 0)
        def axis(z):
            return add("AXIS2_PLACEMENT_3D('',%s,%s,%s)" % (ref(pt(0, 0, z)), ref(zdir), ref(xdir)))
        v0 = add("VERTEX_POINT('',%s)" % ref(pt(r, 0, 0)))
        v1 = add("VERTEX_POINT('',%s)" % ref(pt(r, 0, h)))
        rims = []
        for z, v in ((0, v0), (h, v1)):
            circle = add("CIRCLE('',%s,%r)" % (ref(axis(z)), float(r)))
            rims.append(add("EDGE_CURVE('',%s,%s,%s,.T.)" % (ref(v), ref(v), ref(circle))))
        line = add("LINE('',%s,%s)" % (ref(pt(r, 0, 0)), ref(add("VECTOR('',%s,%r)" % (ref(zdir), float(h))))))
        seam = add("EDGE_CURVE('',%s,%s,%s,.T.)" % (ref(v0), ref(v1), ref(line)))

        def face(edges, surface):
            oriented = [add("ORIENTED_EDGE('',*,*,%s,%s)" % (ref(e), ".T." if fwd else ".F.")) for e, fwd in edges]
            loop = add("EDGE_LOOP('',(%s))" % ",".join(ref(o) for o in oriented))
            bound = add("FACE_OUTER_BOUND('',%s,.T.)" % ref(loop))
            return add("ADVANCED_FACE('',(%s),%s,.T.)" % (ref(bound), ref(surface)))

        side = face([(rims[0], True), (seam, True), (rims[1], False), (seam, False)],
                    add("CYLINDRICAL_SURFACE('',%s,%r)" % (ref(axis(0)), float(r))))
        down = add("AXIS2_PLACEMENT_3D('',%s,%s,%s)" % (ref(pt(0, 0, 0)), ref(d(0, 0, -1)), ref(xdir)))
        bottom = face([(rims[0], False)], add("PLANE('',%s)" % ref(down)))
        top = face([(rims[1], True)], add("PLANE('',%s)" % ref(axis(h))))
        shell = add("CLOSED_SHELL('',(%s,%s,%s))" % (ref(side), ref(bottom), ref(top)))
        return add("MANIFOLD_SOLID_BREP('%s',%s)" % (name, ref(shell)))
    return solid


write("box.step", step_file("box", box_solid("box", 10, 20, 30)))
write("box_assembly.step", step_file("box", box_solid("box", 10, 20, 30), offsets=[(0, 0, 0), (100, 0, 0)]))
write("rod.step", step_file("rod", rod_solid("rod", 1, 40)))
