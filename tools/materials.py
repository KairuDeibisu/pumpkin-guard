#!/usr/bin/env python3
"""Turns WorldGuard's Materials.java into src/materials.txt.

materials.py <Materials.java> <assets folder of Pumpkin, with the datapack>
Every line is a material and one letter for each thing that is true for it, see src/materials.rs.
"""
import json, os, re, sys

java, assets = sys.argv[1:]
tags = assets + '/datapack/data/minecraft/tags/'
source = re.sub(r'/\*.*?\*/|//[^\n]*', '', open(java).read(), flags=re.S)
blocks = json.load(open(assets + '/blocks.json'))['blocks']
blocks = {b['name'] for b in blocks}
items = set(json.load(open(assets + '/items.json')))


def tag(name):
    kind, name = ('item', name[6:]) if name.startswith('ITEMS_') else ('block', name)
    path = f'{tags}{kind}/{name.lower()}.json'
    if not os.path.exists(path):
        print('no such tag here:', kind, name, file=sys.stderr)
        return set()
    return expand(kind, path)


def expand(kind, path):
    found = set()
    for value in json.load(open(path))['values']:
        value = value if isinstance(value, str) else value['id']
        if value.startswith('#'):
            found |= expand(kind, f"{tags}{kind}/{value[1:].removeprefix('minecraft:')}.json")
        else:
            found.add(value.removeprefix('minecraft:'))
    return found


bits = {}
start = source.index('static {')
for name, is_tag, value in (
    (m[2], m[1] == 'putMaterialTag(Tag.', m[3])
    for m in re.finditer(r'(MATERIAL_FLAGS\.put\(Material\.|putMaterialTag\(Tag\.)(\w+),\s*([^;]*?)\);', source[start:])
):
    letters = {'r' if 'RIGHT' in v else 'l' if 'LEFT' in v else 'm' if 'MODIFIES' in v else '' for v in value.split('|')} - {''}
    assert letters or value.strip() == '0', value
    for material in tag(name) if is_tag else [name.lower()]:
        bits[material] = set(letters)
for coral in tag('CORAL_BLOCKS') | tag('CORALS') | tag('WALL_CORALS'):
    bits[coral] = set()
    if 'dead_' + coral in blocks | items:
        bits['dead_' + coral] = set()
for item in items:
    if item.endswith(('_spawn_egg', '_smithing_template')) or item.startswith('music_disc_'):
        bits[item] = set()


def body(function):
    at = source.index(function)
    return source[at:source.index('\n    }\n', at)]


def mark(letter, function):
    text = body(function)
    names = {n for t in re.findall(r'Tag\.(\w+)\.isTagged', text) for n in tag(t)}
    names |= {n.lower() for n in re.findall(r'(?:Material\.|case |,\s*)([A-Z][A-Z0-9_]+)\b', text)}
    for name in names:
        if name in blocks | items:
            # Without a line of its own it counts as modified by clicks.
            bits.setdefault(name, set('rlm')).add(letter)


mark('i', 'boolean isInventoryBlock(')
mark('b', 'boolean isBed(')
mark('a', 'boolean isAnvil(')
mark('u', 'boolean isUseFlagApplicable(')
mark('c', 'boolean isConsideredBuildingIfUsed(Material')
for letter, name in (('s', 'ALL_SIGNS'), ('g', 'LOGS'), ('h', 'ITEMS_CUSHIONS')):
    for material in tag(name):
        bits.setdefault(material, set('rlm')).add(letter)
known = {m: v for m, v in bits.items() if m in blocks | items}
print(len(known), 'materials,', len(set(bits) - set(known)), 'unknown to Pumpkin,', 'without a line:', sorted((blocks | items) - set(known)), file=sys.stderr)
with open(os.path.dirname(os.path.abspath(__file__)) + '/../src/materials.txt', 'w') as out:
    for material in sorted(known):
        out.write(' '.join(filter(None, [material, ''.join(sorted(known[material]))])) + '\n')
