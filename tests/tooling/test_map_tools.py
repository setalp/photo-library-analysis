import hashlib
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).parents[2] / 'scripts/build'))
import maps


class MapPreparationTests(unittest.TestCase):
    def test_producer_preserves_sources_and_english_names_without_network(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fonts = root / 'fonts'
            fonts.mkdir()
            for name in maps.FONT_FILES:
                (fonts / name).write_text('fictional test font/license')
            source = root / 'source.geojson'
            feature = {'type': 'Feature', 'geometry': {'type': 'LineString', 'coordinates': [[8, 42], [8, 42.1]]},
                       'properties': {'highway': 'residential', 'name': 'Original name', 'name:en': 'Example Road'}}
            source.write_text('{"type":"FeatureCollection","features":[\n' + json.dumps(feature) + ',\n' + json.dumps(feature) + '\n]}\n')
            with patch.object(maps, 'font_check'), patch.object(maps.urllib.request, 'urlopen', side_effect=AssertionError('unexpected network')):
                counts = maps.produce(source, root / 'pack', 'fictional', 'v1',
                                      dict(west=7, south=41, east=9, north=43),
                                      dict(url='fixture:no-download', release='fixture-v1', license='fixture', attribution='Fictional fixture'), fonts)
            self.assertEqual(counts, {'street': 1})
            manifest = json.loads((root / 'pack/manifest.json').read_text())
            self.assertEqual(manifest['sources'][0]['sha256'], hashlib.sha256(source.read_bytes()).hexdigest())
            row = json.loads((root / 'pack/features.geojsonl').read_text())
            self.assertEqual(row['names']['name:en'], 'Example Road')
            self.assertEqual(row['names']['name'], 'Original name')
            self.assertEqual(manifest['feature_coverage']['building'], 'unavailable')
            for resource in manifest['files']:
                self.assertEqual(resource['sha256'], maps.sha(root / 'pack' / resource['path']))

    def test_public_catalog_has_fixed_ids_and_hashes_and_no_coordinate_url(self):
        for region in maps.REGIONS.values():
            self.assertEqual(len(region['sha256']), 64)
            self.assertNotIn('?', region['url'])
            self.assertLess(region['bytes'], 64 * 1024 * 1024)
            self.assertIn('coverage_source', region)

    def test_oversized_feature_is_rejected_before_parsing(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / 'source.geojson'
            source.write_text('x' * (2 * 1024 * 1024 + 1))
            with self.assertRaisesRegex(ValueError, '2 MiB'):
                list(maps.source_features(source))

    def test_provider_ids_and_literal_address_components_are_retained(self):
        row = maps.normalized_feature({'type': 'Feature', 'id': 'node/123',
            'geometry': {'type': 'Point', 'coordinates': [8, 42]},
            'properties': {'addr:housenumber': '12', 'addr:street': 'Example Road', 'addr:city': 'Example City'}})
        self.assertEqual(row['id'], 'osm-export-node/123')
        self.assertEqual(row['names']['name'], '12 Example Road, Example City')


if __name__ == '__main__':
    unittest.main()
