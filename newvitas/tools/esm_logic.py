"""Writes copies of Fallout: New Vegas plugins holding what the game's logic reads on the Vita
(NVForever's game layer), for a load order:

- without the landscape (LAND, about two thirds of FalloutNV.esm) and the navmeshes (NAVM,
  NAVI), which New Vitas cooks apart (`nvv-cook`, `nvv-navcook`);
- without the placed references of set dressing (bases STAT, SCOL, TREE, GRAS, MSTT, LIGH,
  ADDN, PWAT: drawn from New Vitas' cooked cells), except those the logic can name: with an
  Editor ID (scripts), persistent, an enable parent or a linked reference of another
  reference, a teleport's destination.

Every record kept is copied byte for byte; the groups' sizes are worked out again; groups
left empty are dropped. The game's files are only read.

Usage: esm_logic.py <Data dir> <out dir> <plugin>...   (the load order, masters first)
"""
import os
import struct
import sys

DROP_SIGS = {b'LAND', b'NAVM', b'NAVI'}
DRESSING = {b'STAT', b'SCOL', b'TREE', b'GRAS', b'MSTT', b'LIGH', b'ADDN', b'PWAT'}
PERSISTENT = 0x400


def records(data, off, end, fn):
    """Calls fn(off, sig, flags, form_id, dsize) for every record in data[off:end]."""
    while off < end:
        sig = data[off:off + 4]
        if sig == b'GRUP':
            gsize = struct.unpack_from('<I', data, off + 4)[0]
            records(data, off + 24, off + gsize, fn)
            off += gsize
        else:
            dsize, flags, fid = struct.unpack_from('<III', data, off + 4)
            fn(off, sig, flags, fid, dsize)
            off += 24 + dsize


def subrecords(data, off, dsize):
    """(sig, payload) of a record's fields (uncompressed records only)."""
    p, end = off + 24, off + 24 + dsize
    big = None
    while p + 6 <= end:
        sig = data[p:p + 4]
        n = struct.unpack_from('<H', data, p + 4)[0]
        if big is not None:
            n, big = big, None
        if sig == b'XXXX':
            big = struct.unpack_from('<I', data, p + 6)[0]
            p += 6 + 4
            continue
        yield sig, data[p + 6:p + 6 + n]
        p += 6 + n


class Plugin:
    def __init__(self, path, index, names):
        self.data = open(path, 'rb').read()
        self.index = index
        hdr_size = struct.unpack_from('<I', self.data, 4)[0]
        masters = [v.split(b'\0')[0].decode('latin1').lower() for s, v in subrecords(self.data, 0, hdr_size) if s == b'MAST']
        self.map = [names.index(m) for m in masters]

    def glob(self, fid):
        """A FormID as written in this plugin, in load-order terms."""
        top = fid >> 24
        idx = self.map[top] if top < len(self.map) else self.index
        return (idx << 24) | (fid & 0xFFFFFF)


def main():
    data_dir, out_dir, names = sys.argv[1], sys.argv[2], sys.argv[3:]
    lower = [n.lower() for n in names]
    plugins = [Plugin(os.path.join(data_dir, n), i, lower) for i, n in enumerate(names)]
    # Pass 1: every form's record type; the references other references name.
    sig_of = {}
    named = set()

    for pl in plugins:
        def see(off, sig, flags, fid, dsize, pl=pl):
            g = pl.glob(fid)
            sig_of[g] = sig
            if sig in (b'REFR', b'ACHR', b'ACRE', b'PGRE') and not flags & 0x40000:
                for s, v in subrecords(pl.data, off, dsize):
                    if s in (b'XESP', b'XLKR', b'XTEL') and len(v) >= 4:
                        # XLKR: keyword then ref in FNV's layout varies; take every FormID.
                        for k in range(0, len(v) - 3, 4):
                            named.add(pl.glob(struct.unpack_from('<I', v, k)[0]))
        records(pl.data, 0, len(pl.data), see)
    print(f'{len(sig_of)} forms, {len(named)} referenced by other references')

    os.makedirs(out_dir, exist_ok=True)
    for pl in plugins:
        stats = {'kept': 0, 'land': 0, 'dressing': 0}
        out = bytearray()

        def keep_ref(off, flags, fid, dsize):
            if flags & PERSISTENT or pl.glob(fid) in named:
                return True
            base, edid = None, False
            for s, v in subrecords(pl.data, off, dsize):
                if s in (b'EDID', b'XRAD'):  # XRAD: a radiation marker (NVForever reads them)
                    edid = True
                elif s == b'NAME' and len(v) >= 4:
                    base = pl.glob(struct.unpack_from('<I', v, 0)[0])
            return edid or sig_of.get(base) not in DRESSING

        def copy(off, end):
            while off < end:
                sig = pl.data[off:off + 4]
                if sig == b'GRUP':
                    gsize = struct.unpack_from('<I', pl.data, off + 4)[0]
                    gtype = struct.unpack_from('<I', pl.data, off + 12)[0]
                    start = len(out)
                    out.extend(pl.data[off:off + 24])
                    copy(off + 24, off + gsize)
                    if len(out) - start == 24 and gtype != 0:
                        del out[start:]
                    else:
                        struct.pack_into('<I', out, start + 4, len(out) - start)
                    off += gsize
                    continue
                dsize, flags, fid = struct.unpack_from('<III', pl.data, off + 4)
                n = 24 + dsize
                if sig in DROP_SIGS:
                    stats['land'] += 1
                elif sig == b'REFR' and not flags & 0x40000 and not keep_ref(off, flags, fid, dsize):
                    stats['dressing'] += 1
                else:
                    out.extend(pl.data[off:off + n])
                    stats['kept'] += 1
                off += n

        copy(0, len(pl.data))
        open(os.path.join(out_dir, names[pl.index]), 'wb').write(out)
        print(f'{names[pl.index]}: {len(pl.data) / 2**20:.1f} -> {len(out) / 2**20:.1f} MiB; {stats["kept"]} records kept, '
              f'{stats["land"]} landscape/navmesh and {stats["dressing"]} set-dressing references left out')


if __name__ == '__main__':
    main()
