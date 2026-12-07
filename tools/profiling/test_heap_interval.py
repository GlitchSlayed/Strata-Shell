"""Regression coverage for cumulative gperftools checkpoint subtraction."""
import importlib.util
from io import BytesIO
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest

module = importlib.util.spec_from_file_location("ranks", Path(__file__).resolve().parents[1] / "profile-ranks.py")
ranks = importlib.util.module_from_spec(module)
module.loader.exec_module(ranks)


class HeapIntervalTests(unittest.TestCase):
    def test_filters_unchanged_stacks_and_keeps_new_and_growing_stacks(self):
        old = b"heap profile:\n0: 0 [2: 32] @ 0x101 0x201\n1: 8 [1: 8] @ 0x301\n"
        new = b"heap profile:\n1: 8 [3: 40] @ 0x101 0x201\n0: 0 [1: 8] @ 0x301\n1: 5 [1: 5] @ 0x101 0x401\n"
        self.assertEqual(ranks.interval_allocations(new, old), [(8, (0x100, 0x200)), (5, (0x100, 0x400))])
        self.assertEqual(ranks.interval_allocations(old, old), [])
        with self.assertRaisesRegex(ValueError, "heap checkpoints"):
            ranks.interval_allocations(new, b"")
        with self.assertRaisesRegex(ValueError, "decreased"):
            ranks.interval_allocations(old, new)

    def test_streamed_samples_preserve_empty_stacks_and_mapping_offsets(self):
        data = (b"heap profile:\n1: 6 [2: 9] @ 0x101 0X000101\n"
                b"0: 0 [1: 5] @ \nMAPPED_LIBRARIES:\n"
                b"0100-0200 r-xp 0010 00:00 123456789/a path/test-bin\n")
        maps = []
        self.assertEqual(list(ranks.heap_stacks(BytesIO(data), "allocated", ranks.HeapAddresses(), maps)),
                         [(9, (0x100, 0x100)), (5, ())])
        self.assertEqual(maps, [(0x100, 0x200, 0x10, "/a path/test-bin")])
        with self.assertRaisesRegex(ValueError, "sample counts"):
            list(ranks.stacks(b"heap profile:\n1: 6 [incomplete] @ 0x101\n", "live"))

    @unittest.skipUnless(shutil.which("zstd") and shutil.which("readelf"), "requires zstd and binutils")
    def test_cli_reads_mixed_checkpoint_formats_and_rejects_damaged_archive(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            old = root / "old.heap"
            new = root / "new.heap"
            old.write_bytes(b"heap profile:\n1: 4 [2: 10] @ 0x0011\n")
            new.write_bytes(b"heap profile:\n1: 2 [3: 16] @ 0x11\n0: 0 [1: 3] @ 0x22\n")
            def compress(path):
                archive = path.with_suffix(".heap.zst")
                subprocess.run(["zstd", "-q", path, "-o", archive], check=True)
                return archive
            old_zst, new_zst = compress(old), compress(new)
            command = [sys.executable, "-B", ranks.__file__, sys.executable]
            for latest, earlier in [(new, old_zst), (new_zst, old), (new_zst, old_zst)]:
                out = subprocess.check_output([*command, latest, "allocated", "--since", earlier])
                self.assertEqual(out, b"weight\tpercent\towner\n9\t100.00\tunmapped / JIT code\n")
            new_zst.write_bytes(new_zst.read_bytes()[:-1])
            failed = subprocess.run([*command, new_zst, "live"], capture_output=True)
            self.assertNotEqual(failed.returncode, 0)
            self.assertEqual(failed.stdout, b"")

    def test_cpu_return_addresses_and_truncated_stacks(self):
        header = struct.pack("<5Q", 0, 3, 0, 2000, 0)
        frames = struct.pack("<4Q", 5, 2, 0x123, 0x201)
        end = struct.pack("<3Q", 0, 1, 0)
        self.assertEqual(list(ranks.stacks(header + frames + end, "cpu")), [(5, (0x123, 0x200))])
        with self.assertRaisesRegex(ValueError, "sample stack"):
            list(ranks.stacks(header + frames[:-1], "cpu"))
        with self.assertRaisesRegex(ValueError, "sample header"):
            list(ranks.stacks(header + frames, "cpu"))

    def test_owner_paths_include_inlined_frames_and_conserve_weight(self):
        symbols = {1: ["grow", "format"], 2: ["strata_shell::paint::{closure#1}", "caller"],
                   3: ["strata_shell::other"]}
        modules = {1: "bin", 2: "bin", 3: "bin", 4: "driver.so"}
        data = [(20, (1, 2, 3)), (3, (4, 2)), (6, (3, 2)), (9, (4,)), (2, ())]
        totals = ranks.rank_samples(data, modules, symbols)
        paths = ranks.rank_samples(data, modules, symbols, "strata_shell::paint")
        self.assertEqual(dict(paths), {"grow <- format <- strata_shell::paint::{closure#1}": 20,
                                       "driver.so <- strata_shell::paint::{closure#1}": 3})
        self.assertEqual(sum(paths.values()), totals["strata_shell::paint"])
        self.assertEqual(ranks.rank_samples(data, modules, symbols, "driver.so"), {"driver.so": 9})
        self.assertEqual(ranks.rank_samples(data, modules, symbols, "unattributed"), {"unattributed": 2})
        self.assertFalse(ranks.rank_samples(data, modules, symbols, "unseen"))

    def test_callee_prefix_selects_deepest_frame_before_owner_and_keeps_unmatched_weight(self):
        symbols = {1: ["<smithay::Context>::create", "smithay::prepare"],
                   2: ["strata_shell::render::{closure#0}", "smithay::outside"],
                   3: ["smithay::link"], 4: ["libc::write"]}
        modules = {i: "binary" for i in symbols}
        samples = [(7, (1, 3, 2)), (5, (3, 2)), (2, (2,)), (4, (4, 2)), (9, (1,)), (1, ())]
        actual = ranks.rank_samples(samples, modules, symbols, "strata_shell::render", "smithay::")
        self.assertEqual(actual, {"<smithay::Context>::create": 7, "smithay::link": 5,
                                  "[no matching callee]": 6})
        self.assertEqual(actual.total(), ranks.rank_samples(samples, modules, symbols)["strata_shell::render"])
        self.assertEqual(ranks.rank_samples(samples, modules, symbols, "unattributed", "smithay::"),
                         {"[no matching callee]": 1})

    def test_through_counts_inline_and_recursive_matches_once(self):
        samples = [(20, (1, 2, 1)), (7, (2,)), (3, (3,)), (2, ())]
        symbols = {1: ["allocate", "tree::capture"], 2: ["tree::capture::{closure#1}"]}
        self.assertEqual(list(ranks.samples_through(samples, symbols, "tree::capture")), samples[:2])
        self.assertEqual(list(ranks.samples_through(samples, symbols, "absent")), [])
