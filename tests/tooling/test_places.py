import hashlib
import json
from pathlib import Path
import sys
import tempfile
import unittest
import zipfile

sys.path.insert(0, str(Path(__file__).parents[2] / 'scripts/build'))
import places


class LocalityBuildTests(unittest.TestCase):
    def test_original_source_names_produce_repeatable_index_and_provenance(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'inputs'
            source.mkdir()
            (source / 'admin1CodesASCII.txt').write_text('XX.01\tExample Region\tOther\n')
            (source / 'countryInfo.txt').write_text('# header\nXX\tXXX\t0\tX\tExample Country\n')
            with zipfile.ZipFile(source / 'cities500.zip', 'w') as archive:
                archive.writestr('cities500.txt', '1\tExample Town\tTown\t\t12.5\t44.3\tP\tPPL\tXX\t\t01\n')
            first = root / 'one/places.zip'
            second = root / 'two/places.zip'
            result = places.build(source, first)
            self.assertEqual(result, places.build(source, second))
            self.assertEqual(first.read_bytes(), second.read_bytes())
            self.assertEqual(result['output_sha256'], hashlib.sha256(first.read_bytes()).hexdigest())
            self.assertEqual(set(result['source_sha256']), set(places.SOURCES))
            self.assertEqual(json.loads(first.with_suffix('.sources.json').read_text()), result)
            with zipfile.ZipFile(first) as archive:
                self.assertEqual(archive.read('places.tsv').decode(),
                                 '1\t12.5\t44.3\tExample Town\tExample Region\tExample Country\n')


if __name__ == '__main__':
    unittest.main()
