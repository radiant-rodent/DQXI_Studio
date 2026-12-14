"""Blender side of the glTF export (tools/model_tool.py export_to_gltf): rebuild what glTF cannot say.

The exporter keeps the game's blending in material extras, which Blender's glTF importer copies into
custom properties but does not use:
  dqxi_mask  {"index": image, "texCoord": 1, "channel": "red" | "one_minus_red" | "alpha" | ...}
             the alpha comes from that channel of a second texture read through the second UV set
             (layered terrain: grass / path / rock painted over each other)
  dqxi_blend "alpha" | "additive" | "multiply"
             additive = glows, mist, light shafts (src * a + dst); multiply = shadow / dirt decals (src * dst)

This file runs inside Blender (bpy), pasted into the script that viewer_rs writes for "Open in Blender";
call dqxi_materials(gltf_path) after the import. Matches the Studio's viewport (viewer_rs/src/render/gpu.rs).
"""


def dqxi_materials(gltf_path):
    import json
    import os

    import bpy

    try:
        with open(gltf_path, encoding="utf-8") as f:
            images = [im.get("uri", "") for im in json.load(f).get("images", [])]
    except (OSError, ValueError):
        images = []
    base_dir = os.path.dirname(os.path.abspath(gltf_path))

    # the second UV set of the meshes using each material (named by the importer, usually "UVMap.001")
    uv2 = {}
    for ob in bpy.data.objects:
        if ob.type != 'MESH' or len(ob.data.uv_layers) < 2:
            continue
        for slot in ob.material_slots:
            if slot.material is not None:
                uv2.setdefault(slot.material.name, ob.data.uv_layers[1].name)

    for mat in bpy.data.materials:
        if not mat.use_nodes or ("dqxi_mask" not in mat and "dqxi_blend" not in mat):
            continue
        nt = mat.node_tree
        nodes, links = nt.nodes, nt.links
        bsdf = next((n for n in nodes if n.type == 'BSDF_PRINCIPLED'), None)
        out = next((n for n in nodes if n.type == 'OUTPUT_MATERIAL'), None)
        if bsdf is None or out is None:
            continue
        tex = next((n for n in nodes if n.type == 'TEX_IMAGE'), None)
        vcol = next((n for n in nodes if n.type == 'VERTEX_COLOR'), None)

        def src(sock):
            return sock.links[0].from_socket if sock.is_linked else None

        colour = src(bsdf.inputs["Base Color"])          # texture * vertex colour (importer's Mix node)
        x = bsdf.location.x - 700

        # ---- alpha: the mask channel replaces the texture alpha, times the vertex alpha
        alpha = src(bsdf.inputs["Alpha"])
        mask = mat.get("dqxi_mask")
        if mask is not None:
            try:
                idx, channel = int(mask["index"]), str(mask.get("channel", "red"))
            except (KeyError, TypeError, ValueError):
                idx, channel = -1, "red"
            path = os.path.join(base_dir, images[idx]) if 0 <= idx < len(images) else ""
            if path and os.path.isfile(path):
                img = bpy.data.images.load(path, check_existing=True)
                img.colorspace_settings.name = 'Non-Color'
                mt = nodes.new('ShaderNodeTexImage')
                mt.name = mt.label = "DQXI mask"
                mt.image = img
                mt.location = (x, -500)
                if tex is not None:
                    mt.extension = tex.extension
                uvn = nodes.new('ShaderNodeUVMap')
                uvn.uv_map = uv2.get(mat.name, "UVMap.001")
                uvn.location = (x - 250, -500)
                links.new(uvn.outputs["UV"], mt.inputs["Vector"])
                if channel.endswith("alpha"):
                    ch = mt.outputs["Alpha"]
                else:
                    sep = nodes.new('ShaderNodeSeparateColor')
                    sep.location = (x + 250, -500)
                    links.new(mt.outputs["Color"], sep.inputs["Color"])
                    ch = sep.outputs[{"green": 1, "blue": 2}.get(channel.replace("one_minus_", ""), 0)]
                if channel.startswith("one_minus_"):
                    inv = nodes.new('ShaderNodeMath')
                    inv.operation = 'SUBTRACT'
                    inv.inputs[0].default_value = 1.0
                    inv.location = (x + 450, -500)
                    links.new(ch, inv.inputs[1])
                    ch = inv.outputs[0]
                alpha = ch
                if vcol is not None:
                    mul = nodes.new('ShaderNodeMath')
                    mul.operation = 'MULTIPLY'
                    mul.location = (x + 650, -500)
                    links.new(ch, mul.inputs[0])
                    links.new(vcol.outputs["Alpha"], mul.inputs[1])
                    alpha = mul.outputs[0]
                links.new(alpha, bsdf.inputs["Alpha"])

        # ---- additive / multiply: unlit, as the game draws them
        blend = mat.get("dqxi_blend")
        if blend in ("additive", "multiply") and colour is not None:
            out_x = out.location.x
            if blend == "additive":
                # result = dst + colour * alpha: an emission seen through a fully clear surface
                em = nodes.new('ShaderNodeEmission')
                em.location = (out_x - 450, 250)
                if alpha is not None:
                    scaled = nodes.new('ShaderNodeMix')
                    scaled.data_type = 'RGBA'
                    scaled.blend_type = 'MULTIPLY'
                    scaled.inputs["Factor"].default_value = 1.0
                    scaled.location = (out_x - 700, 250)
                    links.new(colour, scaled.inputs["A"])
                    links.new(alpha, scaled.inputs["B"])
                    links.new(scaled.outputs["Result"], em.inputs["Color"])
                else:
                    links.new(colour, em.inputs["Color"])
                clear = nodes.new('ShaderNodeBsdfTransparent')
                clear.location = (out_x - 450, 100)
                add = nodes.new('ShaderNodeAddShader')
                add.location = (out_x - 200, 200)
                links.new(clear.outputs[0], add.inputs[0])
                links.new(em.outputs[0], add.inputs[1])
                links.new(add.outputs[0], out.inputs["Surface"])
            else:
                # result = dst * colour: a tinted see-through surface
                tint = nodes.new('ShaderNodeBsdfTransparent')
                tint.location = (out_x - 450, 250)
                links.new(colour, tint.inputs["Color"])
                links.new(tint.outputs[0], out.inputs["Surface"])
            mat["dqxi_note"] = f"{blend} blend: rebuilt unlit; the Principled BSDF is kept for re-export"

        if blend is not None or mask is not None:
            # blended in draw order, not dithered: layered terrain is coplanar with what it paints over
            if hasattr(mat, "surface_render_method"):
                mat.surface_render_method = 'BLENDED'
            elif hasattr(mat, "blend_method"):
                mat.blend_method = 'BLEND'
            if hasattr(mat, "use_transparency_overlap"):
                mat.use_transparency_overlap = False

    _game_light(bpy)

    # pixel look: nearest-neighbour sampling, like the 3DS shows these low-res textures up close
    for mat in bpy.data.materials:
        if mat.use_nodes and mat.node_tree is not None:
            for n in mat.node_tree.nodes:
                if n.type == 'TEX_IMAGE':
                    n.interpolation = 'Closest'


LIGHT_ATTR = "_DQXI_LIGHT"   # glTF custom attribute: the game's baked light per vertex (tools/model_tool.py _baked_light)


def _game_light(bpy):
    """Baked lighting: unlit texture * game light (clamped), as the game and the Studio draw it.

    Each material gets a "DQXI game light" shader next to its Principled BSDF; the scene toggle
    (sidebar > DQXI > Game lighting) switches the output between the two, so Blender exporters still
    find the Principled BSDF (switch it off before exporting to OBJ / glTF)."""
    names = {LIGHT_ATTR, LIGHT_ATTR.lstrip("_")}
    lit_mats = set()
    users = {}
    for ob in bpy.data.objects:
        if ob.type != 'MESH':
            continue
        has = any(a.name in names for a in ob.data.attributes)
        for slot in ob.material_slots:
            if slot.material is not None:
                users.setdefault(slot.material.name, []).append(ob)
                if has:
                    lit_mats.add(slot.material.name)
    if not lit_mats:
        return
    attr_name = next((a.name for ob in bpy.data.objects if ob.type == 'MESH' for a in ob.data.attributes if a.name in names),
                     LIGHT_ATTR)
    # meshes sharing a lit material but without baked light: plain white light, not black
    for name in lit_mats:
        for ob in users.get(name, []):
            me = ob.data
            if attr_name not in me.attributes:
                a = me.attributes.new(attr_name, 'FLOAT_VECTOR', 'POINT')
                a.data.foreach_set("vector", [1.0] * (3 * len(me.vertices)))

    for name in lit_mats:
        mat = bpy.data.materials[name]
        if mat.get("dqxi_blend") in ("additive", "multiply"):
            continue                                   # already unlit (see above)
        nt = mat.node_tree
        nodes, links = nt.nodes, nt.links
        bsdf = next((n for n in nodes if n.type == 'BSDF_PRINCIPLED'), None)
        out = next((n for n in nodes if n.type == 'OUTPUT_MATERIAL'), None)
        if bsdf is None or out is None or "DQXI game light" in nodes:
            continue
        tex = next((n for n in nodes if n.type == 'TEX_IMAGE' and n.name != "DQXI mask"), None)
        alpha = bsdf.inputs["Alpha"].links[0].from_socket if bsdf.inputs["Alpha"].is_linked else None
        x, y = out.location.x - 250, out.location.y - 350

        at = nodes.new('ShaderNodeAttribute')
        at.attribute_type = 'GEOMETRY'
        at.attribute_name = attr_name
        at.location = (x - 900, y - 150)
        mul = nodes.new('ShaderNodeMix')
        mul.data_type = 'RGBA'
        mul.blend_type = 'MULTIPLY'
        mul.clamp_result = True                        # the game clamps texture * light at 1
        mul.inputs["Factor"].default_value = 1.0
        mul.location = (x - 650, y)
        if tex is not None:
            links.new(tex.outputs["Color"], mul.inputs["A"])
        else:
            mul.inputs["A"].default_value = tuple(bsdf.inputs["Base Color"].default_value)
        links.new(at.outputs["Vector"], mul.inputs["B"])
        em = nodes.new('ShaderNodeEmission')
        em.location = (x - 400, y)
        links.new(mul.outputs["Result"], em.inputs["Color"])
        shader = em.outputs[0]
        if alpha is not None:
            clear = nodes.new('ShaderNodeBsdfTransparent')
            clear.location = (x - 400, y + 150)
            mix = nodes.new('ShaderNodeMixShader')
            mix.location = (x - 150, y + 50)
            links.new(alpha, mix.inputs["Fac"])
            links.new(clear.outputs[0], mix.inputs[1])
            links.new(em.outputs[0], mix.inputs[2])
            shader = mix.outputs[0]
        # a frame-less reroute named for the toggle to find the end of the game-light shader
        end = nodes.new('NodeReroute')
        end.name = end.label = "DQXI game light"
        end.location = (x, y + 50)
        links.new(shader, end.inputs[0])
        mat["dqxi_game_light"] = True

    def apply(scene, _ctx=None):
        on = scene.dqxi_game_light
        for mat in bpy.data.materials:
            if not mat.get("dqxi_game_light") or not mat.node_tree:
                continue
            nodes, links = mat.node_tree.nodes, mat.node_tree.links
            out = next((n for n in nodes if n.type == 'OUTPUT_MATERIAL'), None)
            bsdf = next((n for n in nodes if n.type == 'BSDF_PRINCIPLED'), None)
            end = nodes.get("DQXI game light")
            if out is None or bsdf is None or end is None:
                continue
            links.new((end if on else bsdf).outputs[0], out.inputs["Surface"])

    def update(self, ctx):
        apply(self)

    if not hasattr(bpy.types.Scene, "dqxi_game_light"):
        bpy.types.Scene.dqxi_game_light = bpy.props.BoolProperty(
            name="Game lighting", default=True, update=update,
            description="Show the game's baked lighting (unlit). Turn off before exporting, so the exporter sees the plain material")

        class DQXI_PT_light(bpy.types.Panel):
            bl_label = "Game lighting"
            bl_space_type = 'VIEW_3D'
            bl_region_type = 'UI'
            bl_category = "DQXI"

            def draw(self, context):
                self.layout.prop(context.scene, "dqxi_game_light")

        bpy.utils.register_class(DQXI_PT_light)
    apply(bpy.context.scene)
