# Compressed data: in RAM, from the Memory Stick and on the Media Engine

What the PSP's CPU and Media Engine can decode, whether loading compressed files from the Memory Stick pays, and when a
pool of compressed data kept in RAM is worth its cost. **Read section 6 first if you are deciding whether to do it at
all**; the sections before it are the evidence, section 7 is the recipe.

The measured numbers come from PSPBench CMPBENCH (other PSPBench suites where tagged) on a PSP-1000 and a PSP-3008,
firmware 6.61 with ARK, at 333/166 (measured 330.3-330.8 MHz). The two consoles agree within 1.1 % in every decode
cell, Media Engine included. Tables:
[cmpbench/RESULTS.md](https://github.com/SandstoneDev/PSPBench/blob/main/cmpbench/RESULTS.md), report section 11
([docs/REPORT.md](https://github.com/SandstoneDev/PSPBench/blob/main/docs/REPORT.md)), raw logs in
[results/cmpbench/](https://github.com/SandstoneDev/PSPBench/tree/main/results/cmpbench).
The tag `[measured: CMPBENCH]` below means both consoles.

The test data are ten synthetic 256 KB stand-ins for asset types (swizzled T8/T4 and 16-bit textures, s16 strips with
GE packets, float vertices, animation keys, PCM, ADPCM, text, level records), 2.5 MB together, generated on the PSP
with fixed seeds; every decode is compared with the original. They compress like real assets: on one port's own
swizzled textures and s16 models (not published) LZ4HC kept 44 % / 34 % and zstd 19 36 % / 25 %; the synthetic
textures land at 47 % / 34 %, the synthetic geometry at 50 % / 30 % [measured: CMPBENCH]. MB/s below is 10^6 bytes of
decompressed output per second, cold D-cache.

## 1. Decode speed and size

| codec (decoder) | decode MB/s | size of the mix | decoder RAM | licence |
|---|---|---|---|---|
| `memcpy` (libc), for scale | 101.6 | 100 % | 0 | - |
| **LZ4HC 9 data, liblz4 `LZ4_decompress_safe`** | **29.0** | **57.9 %** | **0** | BSD-2 |
| same data, a hand-written decoder with 8-byte wild copies | 28.8 | | 0 | |
| same data, ARK's `LZ4_decompress_fast` (kernel call, custom firmware only) | 31.5 | | 0 | |
| same data, a byte-exact decoder that can decode in place | 23.9 | | 0 | |
| same data, a decoder that stores only whole aligned words | 22.4 | | 0 | |
| LZ4 fast data, liblz4 | 26.5 | 67.1 % | 0 | BSD-2 |
| delta filter (16-bit lanes) + LZ4HC | 19.2 | 50.4 % | 0 | |
| zlib inflate, deflate 9 | 12.8 | 49.4 % | 7 KB + 32 KB window | Zlib |
| firmware `sceKernelDeflateDecompress` (kernel call through ARK) | 10.3 | 49.4 % | - | - |
| zstd 19, window 64 KB | 6.6 | 45.1 % | 94 KB | BSD-3 |
| LZMA2 preset 6, dictionary 256 KB | 2.05 | 39.5 % | 320 KB | 0BSD (xz) |

[measured: CMPBENCH; licences: public, each project's licence file]

- **LZ4 is the only run-time codec on the Allegrex, and it reaches 29 % of `memcpy`.** zstd is 4.4x slower than LZ4
  here, inflate 2.3x, LZMA 14x, for 15-32 % fewer bytes. Do not port zstd, deflate or LZMA for anything decoded while
  the game runs [measured: CMPBENCH; practice].
- Decoder tricks buy nothing: wild copies run at liblz4's speed, and dropping unaligned stores costs 26 %. A decoder
  that may decode in place must copy byte-exactly where the regions overlap, which costs 17 %. The firmware's inflate
  is slower than zlib's and kernel-only. Use liblz4 (CMPBENCH used 1.9.4) or any plain decoder
  [measured: CMPBENCH].
- Speed depends on the data (LZ4HC): incompressible audio 66 MB/s (long literal runs), textures 23-38, geometry 21-23,
  text 20 [measured: CMPBENCH].
- Compressing on the PSP: RLE 15, LZ4 fast 8.7, zstd 1 3.0 MB/s (usable for save data or caches); LZ4HC, zstd 19,
  deflate 9 and LZMA 0.1-0.4 MB/s: offline only. Encoder memory: LZ4 16 KB, LZ4HC 256 KB, zstd 19 (64 KB window)
  1.75 MB, LZMA2 4.07 MB [measured: CMPBENCH].
- Licences for a public repository: LZ4 (`lib/`, BSD-2), zstd (BSD-3), zlib, xz's liblzma (0BSD) are permissive. LZO
  and miniLZO are GPL-2.0-or-later: they would put a closed or permissive project under the GPL
  [public: each project's licence file].

## 2. Loading from the Memory Stick

The same 2.5 MB, one open, 256 KB reads into a 64-byte-aligned buffer (the rules of
[file-io-memory-stick.md](file-io-memory-stick.md)). MB/s of useful (decompressed) data:

| load | PSP-1000 | PSP-3008 | 2.5 MB on the PSP-1000 |
|---|---|---|---|
| raw file | 15.5 | 14.8 | 169 ms |
| LZ4HC, read the whole file, then decode | 13.4 | 13.1 | 196 ms: **slower than raw** |
| **LZ4HC, asynchronous reads overlapped with decoding the blocks already in** | **19.5** | **18.9** | **134 ms (+26 %)** |
| zstd 19, read then decode / overlapped | 5.7 / 6.4 | 5.6 / 6.4 | 464 / 409 ms |

[measured: CMPBENCH]

- Read-then-decode pays only when the compressed size is below 1 - card / decode = 1 - 15.5 / 29 = 47 % of raw
  [derived]. Overlapped, LZ4 pays whenever it shrinks the data, because it decodes faster than the card reads.
- The overlap needs the asynchronous reads at a priority above the decoding thread (`sceIoChangeAsyncPriority`,
  0x10 here); at the default priority async reads overlap 0 % ([file-io-memory-stick.md](file-io-memory-stick.md)
  section 6) [measured: PSP-3008, PSPBench MSBENCH].
- zstd decodes slower than the card reads (6.6 vs 15.5 MB/s): it never pays from the card on this CPU
  [measured: CMPBENCH].
- With the Media Engine decoding too (section 4), an overlapped LZ4 load becomes read-bound: about 27 MB/s useful at
  58 % size [derived].
- Compression does not replace fewer opens: one open costs 15-18 ms, as much as ~230 KB of reading. One archive per
  region first ([streaming-architecture.md](streaming-architecture.md)), then LZ4 blocks inside it [derived from
  MSBENCH and CMPBENCH].

## 3. A compressed pool resident in RAM

2.5 MB pool, blocks compressed separately, 1 KB items fetched; us per fetch (from a raw pool, `memcpy`: 7.3 us):

| | 4 KB blocks | 16 KB | 64 KB |
|---|---|---|---|
| LZ4HC size / one miss | 66.7 % / **116 us** | 62.2 % / 490 us | 59.4 % / 2.2 ms |
| zstd 19 size / one miss | 50.3 % / 660 us | 46.7 % / 2.4 ms | 45.7 % / 9.6 ms |
| LZ4HC + LRU of 256 KB, local access (90 % within +-8 items) | 60 us (57 % hits) | 105 us (80 %) | 281 us (87 %) |
| LZ4HC + LRU of 256 KB, a hot 10 % spread over the pool | 108 us (19 %) | 451 us (10 %) | 1.97 ms (10 %) |

[measured: CMPBENCH]

- A miss decodes the whole block. Keep blocks at **4-16 KB** for anything fetched while the game runs. That is also
  the fastest LZ4 block size: input and output fit the 16 KB D-cache (28 MB/s, against 23 at 256 KB). zstd needs
  16 KB or more [measured: CMPBENCH].
- An LRU of decompressed blocks helps only when accesses cluster. Lay data out so what is used together sits in one
  block (as region archives do), or decode a whole area at load time instead [measured: CMPBENCH; practice].
- RAM: 4 KB LZ4 blocks plus a 256 KB cache hold the 2.5 MB pool in 2.0 MB (-23 %); cold text, script and level data
  alone shrink 65-75 % [measured: CMPBENCH].
- **Small records (1 KB or less) need a dictionary.** 256-byte text lines alone keep 88 % of their size; compressed
  against a shared 32 KB dictionary of the same kind of raw content, 39 %. Offline `LZ4_loadDictHC` +
  `LZ4_compress_HC_continue`, at run time `LZ4_decompress_safe_usingDict`: about 2x the decode time (24 us per
  256-byte record), and the dictionary stays resident. LZ4 with a dictionary on 1 KB records reaches what zstd reaches
  on 4 KB records alone, at a tenth of the time [measured: CMPBENCH].
- Cache side effects are small: a 64 KB decode makes the next read of an 8 KB hot working set 24 us slower; a block
  just decoded is partly still cached (16 KB read 56 us against 81 us cold) [measured: CMPBENCH].

## 4. Decoding on the Media Engine

Takeover, cache protocol and the other rules: [media-engine.md](media-engine.md). Kernel mode, custom firmware.

| LZ4 decode of 40 blocks of 64 KB | PSP-1000 | PSP-3008 |
|---|---|---|
| main CPU alone | 30.2 MB/s | 30.2 MB/s |
| Media Engine alone | 29.9 MB/s | 29.9 MB/s |
| **both, half each** | **58.4 MB/s (1.94x)** | **58.4 MB/s** |
| main CPU's memory-bound work slowed meanwhile | +2.9 % | +2.5 % |
| main CPU's compute-bound work slowed meanwhile | 0 % | 0 % |

[measured: CMPBENCH]

- The ME decodes exactly as fast as the main CPU (same clock, same DDR latency), and the two together nearly double
  the throughput: the bus is not the limit at 58 MB/s [measured: CMPBENCH].
- **Every buffer an ME job touches must lie below 0x09000000.** The ME reaches only 0x08000000-0x08FFFFFF of main RAM
  on both models, and the first 8 MB of that is kernel memory, so ME buffers must sit in the first 8 MB of user
  memory ([media-engine.md](media-engine.md) section 3) [measured: CMPBENCH].
- What worked: a job table in uncached RAM (source, size, destination, capacity, result); the main CPU writes back the
  input, writes back and invalidates each output range before issuing and invalidates it again before reading; the ME
  hit-invalidates input and output, decodes, and hit-writebacks its output; outputs 64-byte aligned and never sharing
  a line with main-CPU data; 64 KB jobs. The ME checks every job (addresses inside its window, sane sizes) before it
  touches memory and publishes its progress per job, so a bad pointer becomes a log line, not a hang
  [measured: CMPBENCH, `cmpbench/me_work.c`, `t_me.c`].

## 5. What to compress, per asset type

| asset | keep compressed in RAM? | compress on the card? | why |
|---|---|---|---|
| swizzled T4/T8 texels the GE reads | **no**: the GE reads them raw, in VRAM or RAM | LZ4 per block (45-50 %) | the GE cannot read compressed data |
| 16-bit textures | no | only if it shrinks (86 % here) | |
| DXT textures | no | no | already compressed, and the slowest GE texture format (below) |
| s16 strips and GE packets | cold copies only | delta + LZ4 (33 %) or LZ4 (50 %) | the delta pass costs 19 % of decode speed |
| animation keys | cold clips: LZ4 or delta + LZ4 (47 / 37 %) | same | decode a clip when it starts, never per frame |
| PCM / ADPCM audio | **no** | **no** (91-100 %) | use ATRAC3 / VAG and stream it ([audio.md](audio.md)) |
| text, scripts, dialogue | **yes**: 1-4 KB blocks, or records + dictionary (35-39 %) | LZ4 | used rarely, compresses best |
| level records, collision grids | yes, for cold zones (25 %) | LZ4 | |
| anything read every frame | **no** | - | 29 MB/s = 34 us of CPU per KB, every frame |

[measured: CMPBENCH; practice]

- **PSP-1000 (32 MB):** a port often has only a few MB free (7.5 MiB beside a 16 MiB heap in PSPBench), so a compressed
  pool for cold data can pay. **PSP-2000 and later (64 MB):** usually not needed; spend the memory, not the CPU
  [measured: PSP-1000 and PSP-3008, PSPBench MEBENCH; practice].

## 6. Situational only: decide whether to use it at all

Compression in RAM is a **capacity tool, not a speed-up**. It trades a memory shortage for decode work and a second
memory tier; adopted where it is not needed it makes a port slower and more complex [practice].

**Use it only when all of these hold** [practice, from the numbers above]:
- **The data does not fit raw.** Typically a PSP-1000 port (user partition ~24 MB, heap ~20 MB; memory-map.md
  section 9). On a PSP-2000 or later with ARK's extra memory (~48 MB of heap) it is rarely needed.
- **What one frame needs does fit raw**: the working set of the next few seconds. If one asset is needed whole every
  frame (a district as one big mesh, one huge texture), compression cannot help: split the asset first.
- **The data compresses**: geometry, T4/T8 texels, animation, level records, text (25-50 % of raw). Not 16-bit
  textures (86 %), not audio (91-100 %), not DXT. DXT is already compressed and the slowest texture format the GE has
  (fill on big textured triangles, Mpix/s: T4 360, T8 270, 16-bit 89, 32-bit 49, DXT1 43
  [measured: PSP-3008, PSPBench GEBENCH]); decode LZ into T4/T8 instead.
- **There is spare decode capacity**: idle CPU time in the frame, or the Media Engine (kernel mode, buffers below
  0x09000000, a real integration cost).

**Size two tiers on purpose.** A raw tier that the GE and the CPU actually use, sized to the working set, plus the
compressed pool. Extra data held = pool size x (1/r - 1), with r = compressed / raw: at the LZ4HC mix (r = 0.579),
+0.73 MB of data per MB given to the pool. A PSP-1000 example: a 6 MB raw tier plus a 10 MB pool hold ~23 MB of data
instead of 16 [derived].

**The GE must never wait for a decode.** Decode **ahead** of need (by player position or scene, as when streaming from
the card) into the raw tier. A block that is not ready at draw time takes the same fallback as any streaming miss
(lower LOD, skip, placeholder), never a synchronous decode in the draw path. For scale: a 4 KB block from the pool
costs 60-116 us, a file open on the card 15-18 ms [measured: CMPBENCH, MSBENCH; practice].

**Decompressed bytes must already be GE-ready.** Swizzle, CLUT, s16/u16 quantisation and the UV rebase are done
offline in the packer; the decoded block is the final buffer the GE reads (with `sceGuTexScale` / `sceGuTexOffset`
applied by the GE itself, [textures-uv.md](textures-uv.md)). If the engine converts formats at load time (float to
s16, linear to swizzled), move that into the packer before adding compression [practice].

**Per-frame budget.** On the main CPU alone, 2 ms per frame buys ~17 random 4 KB misses (~70 KB per frame). With the
Media Engine decoding, the main CPU pays ~2.5-2.9 % and the ME alone sustains ~0.5 MB per 60 fps frame. Many misses
per frame mean the raw tier is too small or the layout has no locality: fix that, not the codec [derived].

**Adopt it behind a measurement** [practice]:
1. Profile first ([optimization-profiling.md](optimization-profiling.md)): frame p50 / p95 and where the memory goes.
   Prove the shortage.
2. Start with the coldest data (text, scripts, far level records), behind a build flag.
3. Count misses per frame, decode us per frame and frame p95 before and after, on hardware. If p95 rises, back it out.
4. Only then move to hotter data (geometry, textures of far zones) or to the Media Engine.

## 7. Recipe for a port

**1. Budget.** Raw data that fits = free memory / size ratio. At the LZ4HC mix (57.9 %), the 7.5 MiB a PSP-1000 program
had free beside a 16 MiB heap holds 12.9 MiB of raw data, the 23.4 MiB of a PSP-3008 40.5 MiB (zstd 19: 16.5 / 51.9
MiB, at 4.4x the decode cost) [derived from CMPBENCH and MEBENCH]. Per type the factor runs from x4 (level records,
text with a dictionary) to x1 (audio). Subtract the block cache and the decode buffers. If the raw data already fits
(most PSP-2000+ ports), keep it raw.

**2. Codec: LZ4.** Compress offline with LZ4HC level 9 (`LZ4_compress_HC`), decode with liblz4's
`LZ4_decompress_safe`: no state, no allocation, 29 MB/s. A custom decoder buys nothing; an in-place one must copy
byte-exactly and costs 17 %. Not zstd, deflate or LZMA for anything decoded during play; not the firmware's inflate
[measured: CMPBENCH].

**3. Container: one archive, LZ4 blocks of 64 KB, an offset table.**
```c
/* file: header, u32 offs[n + 1] (relative to the body), blocks back to back; ONE open */
SceUID fd = sceIoOpen(path, PSP_O_RDONLY, 0);
sceIoChangeAsyncPriority(fd, 0x10);   /* above the decoding thread, or the reads overlap nothing */
/* loop: keep one 256 KB sceIoReadAsync in flight into a 64-byte-aligned buffer; whenever the bytes up to
   offs[b + 1] have arrived (sceIoPollAsync / sceIoWaitAsync), LZ4_decompress_safe() block b into its final place */
```
Overlapped like this, 2.5 MB loads in 134 ms instead of 169 raw; reading first and decoding after takes 196 ms
[measured: CMPBENCH]. The opens still cost the most (15-18 ms each): one archive per region, then compression.

**4. Data that stays compressed in RAM.**
- Only cold data: text, dialogue, scripts, level records of other zones, animation clips not playing, collision of
  far cells. Not audio, not swizzled texels (keep at most a compressed cold copy), nothing touched every frame.
- Blocks of **4-16 KB** (a miss: 116 us at 4 KB, 490 us at 16 KB, 2.2 ms at 64 KB). The ratio gets a little worse
  (4 KB 66.7 %, 64 KB 59.4 %).
- Put what is used together in the same block (sort records by zone, scene, dialogue tree) and keep an LRU of
  decompressed blocks the size of one area's working set: 57-87 % hits with locality, 19 % or less without it (then
  decode the area's blocks at load time instead).
- Records under ~1 KB: compress each against a shared 32 KB dictionary (section 3).
- Decode misses on a worker thread above the game's background threads, or budget them per frame: 10 misses of 4 KB
  = 1.2 ms.
[measured: CMPBENCH; practice]

**5. Filters.** For s16 geometry, animation keys and PCM, a delta on 16-bit lanes (stride = vertex, key frame or
sample frame) before LZ4 saves another 10-25 points (geometry 50 -> 33 %) but costs 19-43 % of the decode speed: use
it for data decoded at load time, not for a resident pool [measured: CMPBENCH].

**6. Two cores** (only with the Media Engine taken over, [media-engine.md](media-engine.md)):
- Allocate the ME's buffers first, so they land low, and check `end <= 0x09000000` before every job. Anything above
  stops the ME with a bus error that looks like an instruction bug.
- Split block-wise: the ME takes every other 64 KB block from the job table, the main CPU decodes the rest, then
  waits for the ME's acknowledgement. 2.5 MB: 87 ms on one core, 45 ms on both; ~3 % main-CPU cost.
- The cache rules and per-job validation of section 4.
[measured: CMPBENCH]

**7. Review checklist** for a port's source ([port-self-audit.md](port-self-audit.md)): `inflate`, `uncompress`,
`ZSTD_decompress`, `lzma_` in per-frame code; decompression after a whole-file `sceIoRead` (read-then-decode);
compressed audio or texels decoded again every time they are used; Media Engine job buffers allocated after the big
heap allocations [practice].

## Sources

- PSPBench CMPBENCH (sources, `cmpbench/RESULTS.md`, `docs/REPORT.md` section 11, raw logs in `results/cmpbench/`),
  MSBENCH, MEBENCH and GEBENCH: https://github.com/SandstoneDev/PSPBench
- LZ4 (liblz4, `lib/` BSD-2-Clause): https://github.com/lz4/lz4
- zstd: https://github.com/facebook/zstd ; zlib: https://zlib.net ; xz / liblzma: https://tukaani.org/xz/
- LZO (GPL-2.0-or-later): https://www.oberhumer.com/opensource/lzo/
- pspsdk `src/user/pspiofilemgr.h` (asynchronous reads and their priority): https://github.com/pspdev/pspsdk
