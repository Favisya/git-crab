from hashlib import sha256
import json
import tempfile
import unittest
from pathlib import Path

import numpy as np
from PIL import Image

from compare import compare, diff


class PixelMeasurement(unittest.TestCase):
    def test_exact_and_per_channel_threshold(self):
        a = np.zeros((1, 3, 3), dtype=np.int16)
        b = a.copy()
        b[0, 1, 2] = 16
        b[0, 2, 0] = 17
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / 'diff.png'
            numbers = diff(a, b, path)
            self.assertEqual(numbers['pixels'], 3)
            self.assertEqual(numbers['different_pixels'], 2)
            self.assertEqual(numbers['pixels_over_16'], 1)
            with Image.open(path) as image:
                self.assertEqual(np.asarray(image).tolist()[0], [0, 1, 2])
            self.assertEqual(diff(a, a, path)['different_pixels'], 0)
            self.assertFalse(diff(a, a[:, :1], path)['dimensions_match'])


class CaptureAcceptance(unittest.TestCase):
    def write_capture(self, directory, side, destination='/project', result='observed'):
        directory.mkdir(exist_ok=True)
        row = {'page': 'project', 'viewport': 'desktop', 'entry': '/project', 'status': 200,
               'destination': destination, 'result': result}
        if result == 'no-browser-document':
            row['status'] = 404
        else:
            image = Image.new('RGB', (2, 1), (100, 100, 100))
            image.save(directory / 'page.webp', lossless=True)
            row.update(image='page.webp', rgb_sha256=sha256(image.tobytes()).hexdigest())
        capture = {'side': side, 'revision': '19.6.2' if side == 'ce' else 'forge', 'fixture': {'id': 1},
                   'account': {'name': 'user'}, 'settings': {}, 'chromium': 'example', 'results': [row]}
        (directory / 'capture.json').write_text(json.dumps(capture))
        return capture

    def test_equal_pixels_still_require_same_content_and_destination(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            ce, forge, output = root/'ce', root/'forge', root/'diff'
            self.write_capture(ce, 'ce')
            self.write_capture(forge, 'forge')
            self.assertEqual(compare(ce, forge, output)['counts'], {'exact': 1})
            self.write_capture(forge, 'forge', destination='/different')
            self.assertEqual(compare(ce, forge, output)['counts'], {'different-destination': 1})
            self.write_capture(forge, 'forge', result='content-mismatch')
            self.assertEqual(compare(ce, forge, output)['counts'], {'candidate-unverified': 1})
            self.write_capture(forge, 'forge', result='no-browser-document')
            row = compare(ce, forge, output)['results'][0]
            self.assertEqual(row['grade'], 'candidate-unverified')
            self.assertNotIn('different_pixels', row)

    def test_inconsistent_fixture_and_tampered_image_are_rejected(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            ce, forge, output = root/'ce', root/'forge', root/'diff'
            self.write_capture(ce, 'ce')
            manifest = self.write_capture(forge, 'forge')
            manifest['fixture']['id'] = 2
            (forge/'capture.json').write_text(json.dumps(manifest))
            with self.assertRaisesRegex(ValueError, 'fixture'):
                compare(ce, forge, output)
            self.write_capture(forge, 'forge')
            Image.new('RGB', (2, 1), (1, 2, 3)).save(forge/'page.webp', lossless=True)
            with self.assertRaisesRegex(ValueError, 'manifest'):
                compare(ce, forge, output)


if __name__ == '__main__':
    unittest.main()
