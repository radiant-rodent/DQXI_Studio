//! Editing the H3D graph the way SPICA's collection classes do: H3DDict (values + Patricia name tree, rebuilt
//! from the names on the next lookup / save), H3DModel.AddMesh / ClearMeshes.

use std::rc::Rc;

use super::graph::*;
use super::schema::Cls;

fn tree_mut(g: &mut Graph, tree: Id) -> &mut Tree { if let Ext::Tree(t) = g.ext_mut(tree) { t } else { panic!("not a name tree") } }
fn tree(g: &Graph, tree: Id) -> &Tree { if let Ext::Tree(t) = g.ext(tree) { t } else { panic!("not a name tree") } }

fn get_bit(name: Option<&[u16]>, bit: u32) -> bool {
    let pos = (bit >> 3) as usize;
    match name { Some(n) if pos < n.len() => (n[pos] >> (bit & 7)) & 1 != 0, _ => false }
}

fn units(n: &Option<Rc<str>>) -> Option<Vec<u16>> { n.as_ref().map(|s| s.encode_utf16().collect()) }

fn traverse(name: Option<&[u16]>, nodes: &[TreeNode], bit: u32) -> (usize, TreeNode) {
    let mut root = nodes[0].clone();
    let mut out = root.left as usize;
    let mut left = nodes[out].clone();
    while root.ref_bit > left.ref_bit && left.ref_bit > bit {
        out = if get_bit(name, left.ref_bit) { left.right as usize } else { left.left as usize };
        root = left;
        left = nodes[out].clone();
    }
    (out, root)
}

fn same(a: &TreeNode, b: &TreeNode) -> bool { a.ref_bit == b.ref_bit && a.left == b.left && a.right == b.right && a.name == b.name }

/// PatriciaTree.Insert
fn insert(nodes: &mut Vec<TreeNode>, name: Option<Rc<str>>, max_len: usize) -> Result<(), String> {
    let u = units(&name);
    let un = u.as_deref();
    let mut bit = ((max_len << 3) as u32).wrapping_sub(1);
    let (index, _) = traverse(un, nodes, 0);
    let other = units(&nodes[index].name);
    while get_bit(other.as_deref(), bit) == get_bit(un, bit) {
        bit = bit.wrapping_sub(1);
        if bit == u32::MAX { return Err("Tree shouldn't contain duplicate keys!".into()); }
    }
    let mut v = TreeNode { ref_bit: bit, left: 0, right: 0, name };
    let (t, root) = traverse(un, nodes, bit);
    if get_bit(un, bit) {
        v.left = t as u16;
        v.right = nodes.len() as u16;
    } else {
        v.left = nodes.len() as u16;
        v.right = t as u16;
    }
    let root_index = nodes.iter().position(|n| same(n, &root)).ok_or("root not in tree")?;
    let mut root = root;
    if get_bit(un, root.ref_bit) { root.right = nodes.len() as u16 } else { root.left = nodes.len() as u16 }
    nodes.push(v);
    nodes[root_index] = root;
    Ok(())
}

/// H3DPatriciaTree.RebuildTree (when names changed)
pub fn rebuild(t: &mut Tree) -> Result<(), String> {
    if !t.rebuild { return Ok(()); }
    let mut nodes = vec![TreeNode { ref_bit: if t.names.is_empty() { 0 } else { u32::MAX }, ..Default::default() }];
    let mut max_len = 0;
    for n in &t.names {
        let l = n.as_ref().ok_or("null name in a dictionary")?.encode_utf16().count();
        max_len = max_len.max(l);
    }
    for n in t.names.clone() { insert(&mut nodes, n, max_len)?; }
    t.nodes = nodes;
    t.rebuild = false;
    Ok(())
}

pub fn dict_values(g: &Graph, dict: Id) -> Id { g.get(dict, "Values").id().expect("dict values") }
fn dict_tree(g: &Graph, dict: Id) -> Id { g.get(dict, "NameTree").id().expect("dict tree") }
pub fn dict_items(g: &Graph, dict: Id) -> Vec<Id> { g.list_ids(dict_values(g, dict)) }

/// INamed.Name of a dict entry (H3DMaterialParams: ModelReference)
pub fn name_of(g: &Graph, id: Id) -> Option<Rc<str>> {
    let f = if g.cls(id) == Some(Cls::MatParams) { "ModelReference" } else { "_Name" };
    g.get(id, f).str().cloned()
}

/// H3DDict.Find: index by name, -1 when absent
pub fn dict_find(g: &Graph, dict: Id, name: &str) -> i32 {
    tree(g, dict_tree(g, dict)).names.iter().position(|n| n.as_deref() == Some(name)).map(|i| i as i32).unwrap_or(-1)
}
pub fn dict_get(g: &Graph, dict: Id, name: &str) -> Option<Id> {
    let i = dict_find(g, dict, name);
    if i < 0 { None } else { dict_items(g, dict).get(i as usize).copied() }
}
pub fn dict_add(g: &mut Graph, dict: Id, item: Id) {
    let name = name_of(g, item);
    let vals = dict_values(g, dict);
    if let Seq::Vals(v) = g.seq_mut(vals) { v.push(V::N(item)); }
    let t = tree_mut(g, dict_tree(g, dict));
    t.names.push(name);
    t.rebuild = true;
}
/// H3DDict.Remove(T): first identical value out of the list, the value's current name out of the tree
pub fn dict_remove(g: &mut Graph, dict: Id, item: Id) {
    let name = name_of(g, item);
    let vals = dict_values(g, dict);
    if let Seq::Vals(v) = g.seq_mut(vals)
        && let Some(i) = v.iter().position(|x| *x == V::N(item)) { v.remove(i); }
    let t = tree_mut(g, dict_tree(g, dict));
    if let Some(i) = t.names.iter().position(|n| *n == name) { t.names.remove(i); }
    t.rebuild = true;
}
pub fn dict_clear(g: &mut Graph, dict: Id) {
    let vals = dict_values(g, dict);
    if let Seq::Vals(v) = g.seq_mut(vals) { v.clear(); }
    let t = tree_mut(g, dict_tree(g, dict));
    t.names.clear();
    t.rebuild = true;
}

fn list_of(g: &Graph, id: Id, f: &str) -> Id { g.get(id, f).id().unwrap_or_else(|| panic!("{f} is null")) }
fn push(g: &mut Graph, list: Id, v: V) { if let Seq::Vals(x) = g.seq_mut(list) { x.push(v) } }

/// H3DModel.AddMesh
pub fn add_mesh(g: &mut Graph, model: Id, mesh: Id) -> Result<(), String> {
    g.set(mesh, "Parent", V::N(model));
    let meshes = list_of(g, model, "Meshes");
    push(g, meshes, V::N(mesh));
    let layer = (g.get(mesh, "Key").as_u32() >> 8) & 3;
    let l = list_of(g, model, ["MeshesLayer0", "MeshesLayer1", "MeshesLayer2", "MeshesLayer3"][layer as usize]);
    push(g, l, V::N(mesh));
    Ok(())
}
pub fn clear_meshes(g: &mut Graph, model: Id) {
    for f in ["Meshes", "MeshesLayer0", "MeshesLayer1", "MeshesLayer2", "MeshesLayer3"] {
        let l = list_of(g, model, f);
        if let Seq::Vals(x) = g.seq_mut(l) { x.clear(); }
    }
}

/// clear and re-fill a dict (rebuilds its name tree from the entries' names)
pub fn dict_readd(g: &mut Graph, dict: Id) {
    let items = dict_items(g, dict);
    dict_clear(g, dict);
    for i in items { dict_add(g, dict, i); }
}

/// every scene dict and each model's materials + skeleton re-filled (BchBuild rebuild-hash)
pub fn readd_all(g: &mut Graph, root: Id) {
    let names = [
        "Models", "Materials", "Shaders", "Textures", "LUTs", "Lights", "Cameras", "Fogs", "SkeletalAnimations",
        "MaterialAnimations", "VisibilityAnimations", "LightAnimations", "CameraAnimations", "FogAnimations", "Scenes",
    ];
    for n in names {
        let d = g.get(root, n).id().unwrap();
        dict_readd(g, d);
    }
    let models = dict_items(g, g.get(root, "Models").id().unwrap());
    for m in models {
        for n in ["Materials", "Skeleton"] {
            let d = g.get(m, n).id().unwrap();
            dict_readd(g, d);
        }
    }
}
