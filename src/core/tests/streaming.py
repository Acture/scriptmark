"""Focused wire regressions, executed by harness.rs with common.py in this namespace."""

import unittest
from unittest import mock


class StreamingTests(unittest.TestCase):
    def body(self, raw):
        try:
            return b"".join(raw._blocks())
        finally:
            raw.close()

    def test_spills_bound_storage_and_batch_small_writes(self):
        class File(io.BytesIO):
            def __init__(self):
                super().__init__()
                self.writes = 0
                self.peak = 0

            def write(self, data):
                self.writes += 1
                n = super().write(data)
                self.peak = max(self.peak, super().tell())
                return n

        for size in (63, 64, 65, 256, 257, 513):
            files = []
            def opened():
                handle = File()
                files.append(handle)
                return handle
            with mock.patch.dict(globals(), CHUNK=64, SPILL=256), mock.patch.object(
                tempfile, "TemporaryFile", side_effect=opened
            ):
                cap = _Capture(None, False)
                for _ in range(size):
                    cap.write(b"x")
                    self.assertLessEqual(len(cap.buf), CHUNK)
                raw = cap.finish()
                self.assertEqual(raw.size, size)
                self.assertEqual(self.body(raw), b"x" * size)
            self.assertTrue(all(f.closed for f in files))
            self.assertTrue(all(f.peak <= 256 for f in files))
            self.assertLessEqual(sum(f.writes for f in files), (size + 63) // 64)
            self.assertEqual(len(files), 0 if size <= 64 else (size + 255) // 256)

    def test_record_bytes_keep_json_escaping_and_value_semantics(self):
        cycle = []
        cycle.append(cycle)
        values = [
            "x" * 8191 + '\\"\n\x00中😀\ud800' + "y" * 8192,
            [True, None, -1, 2**70, -10**5000, float("inf"), 1.25],
            {"set": {3, 1, 2}, "mixed": {1, "a"}, "cycle": cycle},
        ]
        for value in values:
            expected = json.dumps(to_json(value), ensure_ascii=False, separators=(",", ":")).encode("utf-8", "replace")
            self.assertEqual(self.body(wire(value)), expected)

    def test_limits_count_utf8_and_record_separator_spaces(self):
        for value in ("中", "\x00", [1, 2], {"a": 1}):
            size = len(json.dumps(to_json(value), ensure_ascii=False).encode("utf-8"))
            with mock.patch.dict(globals(), VALUE_LIMIT=size):
                raw = wire(value)
                self.assertIsInstance(raw, _Raw)
                self.body(raw)
            with mock.patch.dict(globals(), VALUE_LIMIT=size - 1):
                self.assertEqual(wire(value), {"$too_large": f"more than {size - 1} bytes of JSON"})

    def test_string_subclasses_keep_their_real_text_and_dictionary_keys(self):
        class ZeroLength(str):
            def __len__(self):
                return 0

        class ChangedSlice(str):
            def __getitem__(self, key):
                return "forged"

        class ChangedText(str):
            def __str__(self):
                return "forged"

        class RaisingText(str):
            def __len__(self):
                raise AssertionError("called overridden length")

            def __getitem__(self, key):
                raise AssertionError("called overridden slice")

            def __str__(self):
                raise AssertionError("called overridden str")

        for plain in ("correct", "x" * 8191 + '\\"\n\x00中😀\ud800' + "y" * 8192):
            for kind in (str, ZeroLength, ChangedSlice, ChangedText, RaisingText):
                for encoder in (wire, transfer):
                    for as_key in (False, True):
                        with self.subTest(length=len(plain), kind=kind.__name__, encoder=encoder.__name__, as_key=as_key):
                            value = {kind(plain): 1} if as_key else kind(plain)
                            expected = {plain: 1} if as_key else plain
                            encoded = json.dumps(expected, ensure_ascii=False, separators=(",", ":")).encode("utf-8", "replace")
                            actual = self.body(encoder(value))
                            if encoder is transfer and as_key:
                                self.assertEqual(decode(json.loads(actual)), json.loads(encoded))
                            else:
                                self.assertEqual(actual, encoded)

    def test_oversized_values_stop_before_visiting_the_tail(self):
        class Tail(list):
            def __iter__(self):
                yield "x" * 1024
                raise AssertionError("visited the tail after the limit")
        with mock.patch.dict(globals(), VALUE_LIMIT=128, TRANSFER_LIMIT=128):
            self.assertIn("$too_large", wire(Tail()))
            marker = transfer(Tail())
            self.assertEqual(marker["$"], "too_large")
            self.assertGreater(marker["size"], TRANSFER_LIMIT)

    def test_transfer_keeps_cycles_shared_refs_and_tuple_back_edges(self):
        leaf = {}
        leaf["self"] = leaf
        back = []
        pair = (back,)
        back.append(pair)
        rebuilt = decode(json.loads(self.body(transfer([leaf, leaf, pair, pair]))))
        self.assertIs(rebuilt[0], rebuilt[1])
        self.assertIs(rebuilt[0]["self"], rebuilt[0])
        self.assertIs(rebuilt[2], rebuilt[3])
        self.assertEqual(rebuilt[2][0], ["<cycle>"])

    def test_cutoff_exception_and_finish_failure_close_spills(self):
        real_open = tempfile.TemporaryFile
        files = []
        def opened():
            f = real_open()
            files.append(f)
            return f
        class Broken(list):
            def __iter__(self):
                yield "x" * 200
                raise ValueError("tail failed")
        with mock.patch.dict(globals(), CHUNK=64, SPILL=256, VALUE_LIMIT=512, TRANSFER_LIMIT=512), mock.patch.object(
            tempfile, "TemporaryFile", side_effect=opened
        ):
            for encoder in (wire, transfer):
                with self.assertRaisesRegex(ValueError, "tail failed"):
                    encoder(Broken())
                self.assertTrue(all(f.closed for f in files))
                encoder(["x" * 200] * 20)
                self.assertTrue(all(f.closed for f in files))
            cap = _Capture(None, False)
            cap.write(b"x" * 65)
            with mock.patch.object(cap.file, "flush", side_effect=OSError("disk full")):
                with self.assertRaisesRegex(OSError, "disk full"):
                    cap.finish()
            self.assertTrue(all(f.closed for f in files))

    def test_failed_send_closes_nested_raws(self):
        raw = encode("x" * (CHUNK + 1))
        handles = list(raw._files)
        with mock.patch.dict(globals(), write_all=mock.Mock(side_effect=BrokenPipeError)):
            with self.assertRaises(BrokenPipeError):
                send(-1, {"value": raw})
        self.assertTrue(raw._closed)
        self.assertTrue(all(f.closed for f in handles))

    def test_truncated_and_oversized_frames_are_refused(self):
        with mock.patch.dict(globals(), read_exact=mock.Mock(side_effect=[HEADER.pack(10)])):
            with self.assertRaises(Oversized):
                receive(-1, 9)
        with mock.patch.dict(globals(), read_exact=mock.Mock(side_effect=[HEADER.pack(10), Closed()])):
            with self.assertRaises(Closed):
                receive(-1, 10)
        with self.assertRaises(Garbled):
            parse(b'{"broken":')


unittest.main(argv=["streaming"], verbosity=2)
