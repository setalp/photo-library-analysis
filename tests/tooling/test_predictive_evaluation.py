"""Fictional mechanics only; no representative-household or model quality claim."""
import copy
import hashlib
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

DIRECTORY = Path(__file__).resolve().parents[2] / 'scripts/evaluation'
sys.path.insert(0, str(DIRECTORY))
import contracts as evaluation_contracts
import scoring as evaluation_scoring
spec = importlib.util.spec_from_file_location('predictive_benchmark', DIRECTORY / 'benchmark.py')
benchmark_cli = importlib.util.module_from_spec(spec)
spec.loader.exec_module(benchmark_cli)
spec = importlib.util.spec_from_file_location('predictive_engine_adapter', DIRECTORY / 'engine_adapter.py')
engine_adapter = importlib.util.module_from_spec(spec)
spec.loader.exec_module(engine_adapter)
sys.path.remove(str(DIRECTORY))


def h(value):
    return hashlib.sha256(value.encode()).hexdigest()


def unknown_period():
    return {'precision': 'unknown', 'start': None, 'end': None}


def fixture():
    sources = [{'sha256': h('source' + str(i)), 'path': 'source' + str(i),
                'copy_group': 'copy' + str(i), 'episode_group': 'episode' + str(i)} for i in range(3)]
    entities = [{'truth_id': name, 'kind': 'person', 'occurrences': [
        {'source_sha256': source['sha256'], 'region': box} for source in sources]}
        for name, box in [('truth-a', [0, 0, 0.4, 0.4]), ('truth-b', [0.5, 0.5, 0.4, 0.4])]]
    opportunity = {'id': 'parent', 'domain': 'relationships', 'question_id': 'relationship-a-b',
                   'slot': 'kinship', 'subjects': ['truth-a', 'truth-b'], 'directed': True,
                   'explicit': True, 'truth_status': 'known', 'observability': 'in_library',
                   'period': unknown_period(), 'source_sha256s': [sources[0]['sha256']],
                   'source_evidence_complete': True, 'values': [None],
                   'tolerance': {'date_days': 0, 'predicates': ['parent_of'], 'geographic_granularity': []},
                   'annotation_provenance': 'Fictional engine regression, not a real family'}
    benchmark = {'schema_version': evaluation_contracts.BENCHMARK, 'benchmark_id': 'fictional-contract-1',
                 'data_class': 'fictional', 'annotation_provenance': 'Authored fictional contract cases',
                 'rules': evaluation_contracts.read(DIRECTORY / 'rules-v1.json'),
                 'libraries': [{'id': 'library', 'household_id': 'fictional-household', 'origin_id': 'fictional-origin',
                                'split': 'development', 'sources': sources, 'entities': entities,
                                'opportunities': [opportunity]}]}
    experiment = {'schema_version': evaluation_contracts.EXPERIMENT, 'experiment_id': 'fixture',
                  'configuration_id': 'baseline', 'baseline_id': 'baseline', 'component': 'reasoning',
                  'model_id': 'fictional', 'quantization': 'none', 'worker_version': 'fictional-v1',
                  'runtime_version': 'fictional-v1', 'policy_version': 'candidate-policy-v1',
                  'budget_version': 'analysis-effort-v1', 'hardware': 'fictional', 'os': 'fictional',
                  'adapter_version': 'fixture-v1', 'model_sha256': h('model'), 'quantization_sha256': h('quantization'),
                  'worker_sha256': h('worker'), 'prompt_sha256': h('prompt'), 'adapter_sha256': h('adapter'),
                  'benchmark_sha256': evaluation_contracts.digest(benchmark),
                  'rules_sha256': evaluation_contracts.digest(benchmark['rules']),
                  'split': 'development', 'track': 'fixed_evidence_reasoning', 'ablation': 'baseline',
                  'comparison_basis': 'identical_inputs', 'candidate_index': 0, 'adapter_revision': 0,
                  'observation_width': 1, 'selected_inputs': {'library': [sources[0]['sha256']]}}
    entities = [dict(entity, id='runtime-' + entity['truth_id'][-1]) for entity in entities]
    for entity in entities:
        del entity['truth_id']
    prediction = {'id': 'prediction', 'domain': 'relationships', 'slot': 'kinship', 'predicate': 'parent_of',
                  'subjects': ['runtime-a', 'runtime-b'], 'directed': True, 'value': None,
                  'period': unknown_period(), 'leading': True, 'rank': 1, 'source_sha256s': [sources[0]['sha256']]}
    run = {'library_id': 'library', 'outcome': 'complete', 'publication_revision': 'fictional-publication',
           'attempt_outcomes': [], 'entities': entities, 'predictions': [prediction], 'audits': [],
           'metrics': {'elapsed_seconds': 10, 'cold_seconds': None, 'warm_seconds': None, 'startup_seconds': None,
                       'peak_aggregate_memory_bytes': None, 'swap_growth_bytes': None}, 'cancellation_resume': None}
    result = {'schema_version': evaluation_contracts.RESULT, 'experiment_sha256': evaluation_contracts.digest(experiment),
              'libraries': [run]}
    return benchmark, experiment, result


def scored(benchmark, experiment, result):
    experiment = copy.deepcopy(experiment)
    result = copy.deepcopy(result)
    experiment['benchmark_sha256'] = evaluation_contracts.digest(benchmark)
    result['experiment_sha256'] = evaluation_contracts.digest(experiment)
    evaluation_contracts.validate_benchmark(benchmark)
    evaluation_contracts.validate_experiment(experiment, benchmark)
    evaluation_contracts.validate_result(result, experiment, benchmark)
    return evaluation_scoring.score(benchmark, experiment, result)


class PredictiveEvaluationContracts(unittest.TestCase):
    def test_valid_fictional_manifest_does_not_claim_quality(self):
        benchmark, experiment, result = fixture()
        report = scored(benchmark, experiment, result)
        self.assertEqual(report['quality_evidence'], 'fictional_engineering_only')
        self.assertEqual(report['domains']['relationships']['totals']['tp'], 1)
        self.assertEqual(report['overall']['recall'], 1)

    def test_household_origin_source_and_truth_split_leakage_are_rejected(self):
        benchmark, _, _ = fixture()
        for shared in ('household_id', 'origin_id', 'source', 'truth'):
            data = copy.deepcopy(benchmark)
            extra = copy.deepcopy(data['libraries'][0])
            extra.update(id='second', split='acceptance', household_id='second-household', origin_id='second-origin')
            if shared in ('household_id', 'origin_id'):
                extra[shared] = data['libraries'][0][shared]
            elif shared == 'truth':
                replacement = h('new source')
                extra['sources'] = [dict(extra['sources'][0], sha256=replacement)]
                for entity in extra['entities']:
                    entity['occurrences'] = [dict(entity['occurrences'][0], source_sha256=replacement)]
                extra['opportunities'][0]['source_sha256s'] = [replacement]
            data['libraries'].append(extra)
            with self.subTest(shared=shared), self.assertRaises(ValueError):
                evaluation_contracts.validate_benchmark(data)

    def test_duplicate_semantic_annotations_and_invalid_dates_rejected(self):
        benchmark, _, _ = fixture()
        duplicate = copy.deepcopy(benchmark['libraries'][0]['opportunities'][0])
        duplicate['id'] = 'different-id-same-opportunity'
        benchmark['libraries'][0]['opportunities'].append(duplicate)
        with self.assertRaisesRegex(ValueError, 'semantic'):
            evaluation_contracts.validate_benchmark(benchmark)
        for value in ({'precision': 'day', 'start': '2025-02-29', 'end': None},
                      {'precision': 'year', 'start': '2025-01-01', 'end': None},
                      {'precision': 'recurring_window', 'start': '12-30', 'end': '01-02',
                       'wraps_year': False, 'calendar': 'gregorian'}):
            with self.assertRaises(ValueError):
                evaluation_contracts.period(value)
        evaluation_contracts.period({'precision': 'recurring_window', 'start': '02-29', 'end': '02-29',
                                     'wraps_year': False, 'calendar': 'gregorian'})

    def test_source_hash_verification_and_escape(self):
        benchmark, _, _ = fixture()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for source in benchmark['libraries'][0]['sources']:
                (root / source['path']).write_text(source['path'])
            self.assertEqual(evaluation_contracts.verify_sources(benchmark, root), 3)
            (root / 'source0').write_text('changed')
            with self.assertRaisesRegex(ValueError, 'hash mismatch'):
                evaluation_contracts.verify_sources(benchmark, root)
        benchmark['libraries'][0]['sources'][0]['path'] = '../private'
        with self.assertRaisesRegex(ValueError, 'inside'):
            evaluation_contracts.validate_benchmark(benchmark)

    def test_fixed_occurrence_mapping_reports_impurity_and_fragmentation(self):
        benchmark, experiment, result = fixture()
        run = result['libraries'][0]
        first = run['entities'][0]
        fragment = copy.deepcopy(first)
        fragment['id'] = 'fragment-a'
        fragment['occurrences'] = first['occurrences'][1:]
        first['occurrences'] = first['occurrences'][:1]
        run['entities'].append(fragment)
        duplicate = copy.deepcopy(run['predictions'][0])
        duplicate.update(id='duplicate', subjects=['fragment-a', 'runtime-b'])
        run['predictions'].append(duplicate)
        report = scored(benchmark, experiment, result)
        self.assertEqual(report['libraries'][0]['alignment']['fragmented_truth_identities'], {'truth-a': 2})
        self.assertEqual(report['domains']['relationships']['totals']['tp'], 1)
        self.assertEqual(report['domains']['relationships']['totals']['duplicates'], 1)
        first['occurrences'].extend(run['entities'][1]['occurrences'])
        run['entities'][1]['occurrences'] = []
        report = scored(benchmark, experiment, result)
        self.assertEqual(report['libraries'][0]['alignment']['mixed_cluster_count'], 1)
        self.assertEqual(report['libraries'][0]['alignment']['mapping']['runtime-a'], 'truth-b')
        self.assertEqual(report['domains']['relationships']['totals']['tp'], 0)

    def test_occurrence_matching_is_one_to_one_and_ties_do_not_choose_claim_truth(self):
        benchmark, _, result = fixture()
        library, run = benchmark['libraries'][0], result['libraries'][0]
        run['entities'] = [{'id': 'mixed', 'kind': 'person', 'occurrences': [
            library['entities'][0]['occurrences'][0], library['entities'][1]['occurrences'][0]]}]
        mapping, diagnostics = evaluation_scoring.align_entities(library, run, 0.5)
        self.assertIsNone(mapping['mixed'])
        self.assertEqual(diagnostics['clusters'][0]['purity'], 0.5)

    def test_document_only_alignment_requires_a_source_anchor_not_a_shared_name(self):
        benchmark, _, result = fixture()
        library, run = benchmark['libraries'][0], result['libraries'][0]
        library['entities'] = [{'truth_id': 'document-person', 'kind': 'person', 'occurrences': [],
                                'source_identity': h('source-and-region-and-exact-literal'), 'name': 'Shared name'}]
        run['entities'] = [{'id': 'document-runtime', 'kind': 'person', 'occurrences': [], 'name': 'Shared name'}]
        mapping, _ = evaluation_scoring.align_entities(library, run, 0.5)
        self.assertIsNone(mapping['document-runtime'])
        run['entities'][0]['source_identity'] = library['entities'][0]['source_identity']
        mapping, _ = evaluation_scoring.align_entities(library, run, 0.5)
        self.assertEqual(mapping['document-runtime'], 'document-person')

    def test_abstention_and_unknown_truth_denominators(self):
        benchmark, experiment, result = fixture()
        result['libraries'][0]['predictions'] = []
        domain = scored(benchmark, experiment, result)['domains']['relationships']
        self.assertIsNone(domain['precision'])
        self.assertEqual(domain['recall'], 0)
        self.assertEqual(domain['f2'], 0)
        self.assertEqual(domain['totals']['fn'], 1)
        benchmark['libraries'][0]['opportunities'][0]['truth_status'] = 'unknown'
        domain = scored(benchmark, experiment, result)['domains']['relationships']
        self.assertIsNone(domain['recall'])
        self.assertIsNone(domain['f2'])

    def test_sampling_misses_count_but_absent_life_opportunities_are_separate(self):
        benchmark, experiment, result = fixture()
        result['libraries'][0]['predictions'] = []
        opportunity = benchmark['libraries'][0]['opportunities'][0]
        opportunity['observability'] = 'outside_sample'
        domain = scored(benchmark, experiment, result)['domains']['relationships']
        self.assertEqual(domain['totals']['fn'], 1)
        opportunity['observability'] = 'absent'
        domain = scored(benchmark, experiment, result)['domains']['relationships']
        self.assertIsNone(domain['recall'])
        self.assertEqual(domain['whole_life_completeness'], 0)

    def test_reversed_parent_and_wrong_citation_are_critical(self):
        benchmark, experiment, result = fixture()
        prediction = result['libraries'][0]['predictions'][0]
        prediction['subjects'].reverse()
        domain = scored(benchmark, experiment, result)['domains']['relationships']['totals']
        self.assertEqual((domain['tp'], domain['fp'], domain['fn'], domain['wrong_direction'], domain['critical_errors']), (0, 1, 1, 1, 1))
        prediction['subjects'].reverse()
        prediction['source_sha256s'] = [h('not in library')]
        domain = scored(benchmark, experiment, result)['domains']['relationships']['totals']
        self.assertEqual(domain['wrong_source'], 1)
        self.assertEqual(domain['critical_errors'], 1)

    def test_literal_wrong_person_is_bound_by_source_even_without_subject_overlap(self):
        benchmark, experiment, result = fixture()
        opportunity = benchmark['libraries'][0]['opportunities'][0]
        opportunity.update(domain='identity', slot='date_of_birth', subjects=['truth-a'], values=['2000-01-02'])
        opportunity['tolerance']['predicates'] = ['date_of_birth']
        prediction = result['libraries'][0]['predictions'][0]
        prediction.update(domain='identity', slot='date_of_birth', predicate='date_of_birth',
                          subjects=['runtime-b'], value='2000-01-02')
        domain = scored(benchmark, experiment, result)['domains']['identity']['totals']
        self.assertEqual((domain['wrong_person'], domain['critical_errors'], domain['tp'], domain['fn']), (1, 1, 0, 1))

    def test_compatible_roles_and_top_three_candidates_score_separately(self):
        benchmark, experiment, result = fixture()
        opportunity = copy.deepcopy(benchmark['libraries'][0]['opportunities'][0])
        opportunity.update(id='colleague', directed=False)
        opportunity['tolerance']['predicates'] = ['colleague_of']
        benchmark['libraries'][0]['opportunities'].append(opportunity)
        candidate = copy.deepcopy(result['libraries'][0]['predictions'][0])
        candidate.update(id='colleague', predicate='colleague_of', directed=False, leading=False, rank=3)
        result['libraries'][0]['predictions'].append(candidate)
        domain = scored(benchmark, experiment, result)['domains']['relationships']
        self.assertEqual(domain['recall'], 0.5)
        self.assertEqual(domain['candidate_top3_recall'], 1)
        candidate['leading'] = True
        self.assertEqual(scored(benchmark, experiment, result)['domains']['relationships']['totals']['tp'], 2)

    def test_unknown_claims_and_audited_extras_never_receive_automatic_credit(self):
        benchmark, experiment, result = fixture()
        prediction = result['libraries'][0]['predictions'][0]
        benchmark['libraries'][0]['opportunities'][0]['truth_status'] = 'unknown'
        domain = scored(benchmark, experiment, result)['domains']['relationships']
        self.assertEqual(domain['totals']['unknown_truth_claims'], 1)
        self.assertIsNone(domain['precision'])
        result['libraries'][0]['audits'] = [{'prediction_id': prediction['id'], 'status': 'unverifiable',
                                            'blinded': True, 'provenance': 'Unknown fictional answer'}]
        self.assertEqual(scored(benchmark, experiment, result)['domains']['relationships']['totals']['unverifiable'], 1)
        result['libraries'][0]['audits'] = []
        prediction['slot'] = 'unannotated-new-slot'
        run = result['libraries'][0]
        self.assertEqual(scored(benchmark, experiment, result)['domains']['relationships']['totals']['unchecked'], 1)
        for status, expected_fp, expected_correct in [('verified_false', 1, 0), ('verified_correct', 0, 1), ('unverifiable', 0, 0)]:
            run['audits'] = [{'prediction_id': prediction['id'], 'status': status, 'blinded': True, 'provenance': 'Fictional blinded audit'}]
            domain = scored(benchmark, experiment, result)['domains']['relationships']['totals']
            self.assertEqual((domain['tp'], domain['fp'], domain['verified_correct_extras']), (0, expected_fp, expected_correct))

    def test_date_and_geographic_precision_are_not_upgraded(self):
        expected = {'precision': 'recurring_window', 'start': '12-28', 'end': '01-04', 'wraps_year': True, 'calendar': 'gregorian'}
        self.assertTrue(evaluation_scoring.period_matches(expected, expected, 0))
        self.assertFalse(evaluation_scoring.period_matches(dict(expected, start='12-29'), expected, 10))
        opportunity = {'values': [{'extent': {'latitude_deg': 0, 'longitude_deg': 179.999, 'radius_m': 500}}],
                       'tolerance': {'geographic_granularity': ['street']}}
        prediction = {'value': {'latitude_deg': 0, 'longitude_deg': -179.999, 'granularity': 'building'}}
        self.assertFalse(evaluation_scoring.value_matches(prediction, opportunity))
        prediction['value']['granularity'] = 'street'
        self.assertTrue(evaluation_scoring.value_matches(prediction, opportunity))

    def test_paired_household_bootstrap_and_fictional_promotion_block(self):
        benchmark, experiment, result = fixture()
        baseline_result = copy.deepcopy(result)
        baseline_result['libraries'][0]['predictions'] = []
        baseline = scored(benchmark, experiment, baseline_result)
        candidate = scored(benchmark, experiment, result)
        decision = evaluation_scoring.compare(benchmark, experiment, experiment, baseline, candidate, 'system')
        self.assertEqual(decision['decision'], 'retain_baseline')
        self.assertEqual(decision['route'], 'system_coverage')
        self.assertEqual(decision['uncertainty']['resamples'], 10000)
        self.assertEqual(decision['uncertainty']['intervals']['f2']['lower'], 1)
        self.assertIn('New leading claims lack blinded audit', decision['blockers'])
        self.assertIn('Fictional fixtures establish mechanics, not real-world quality', decision['blockers'])
        second = evaluation_scoring.paired_uncertainty(baseline, candidate, benchmark['rules'])
        self.assertEqual(second, decision['uncertainty'])

    def test_macro_averaging_does_not_weight_prolific_libraries(self):
        benchmark, experiment, result = fixture()
        report = scored(benchmark, experiment, result)
        first = report['libraries'][0]
        second = copy.deepcopy(first)
        second['library_id'] = 'second'
        second['domains']['relationships'].update(precision=0, recall=0, f2=0)
        second['domains']['relationships']['tp'] = 0
        second['domains']['relationships']['fp'] = 1000
        aggregate = evaluation_scoring.aggregate([first, second], benchmark['rules'])
        self.assertEqual(aggregate['overall']['precision'], 0.5)

    def test_runner_hides_truth_and_reuses_successful_attempts(self):
        benchmark, experiment, result = fixture()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for source in benchmark['libraries'][0]['sources']:
                (root / source['path']).write_text(source['path'])
            adapter = root / 'adapter'
            adapter.write_text('#!' + sys.executable + '\nimport json,sys\nr=json.load(sys.stdin)\n'
                               'assert "opportunities" not in r and "entities" not in r\n'
                               'assert "truth-a" not in json.dumps(r)\n'
                               'print(' + repr(json.dumps(result['libraries'][0])) + ')\n')
            adapter.chmod(0o755)
            experiment['adapter_sha256'] = hashlib.sha256(adapter.read_bytes()).hexdigest()
            first = benchmark_cli.run_adapter(benchmark, experiment, root, root / 'output', adapter, [], 5)
            second = benchmark_cli.run_adapter(benchmark, experiment, root, root / 'output', adapter, [], 5)
            self.assertEqual(first, second)
            ledgers = [json.loads(path.read_text()) for path in (root / 'output').glob('*.json')]
            self.assertEqual([len(ledger['attempts']) for ledger in ledgers if 'attempts' in ledger], [1])
            self.assertEqual(first['libraries'][0]['outcome'], 'complete')

    def test_abandoned_runner_reservation_stays_charged_and_retry_is_explicit(self):
        benchmark, experiment, result = fixture()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for source in benchmark['libraries'][0]['sources']:
                (root / source['path']).write_text(source['path'])
            adapter = root / 'adapter'
            adapter.write_text('#!' + sys.executable + '\nimport sys\nsys.exit(1)\n')
            adapter.chmod(0o755)
            experiment['adapter_sha256'] = hashlib.sha256(adapter.read_bytes()).hexdigest()
            benchmark_cli.run_adapter(benchmark, experiment, root, root / 'output', adapter, [], 5)
            ledger_path = next(path for path in (root / 'output').glob('*.json') if 'attempts' in json.loads(path.read_text()))
            ledger = json.loads(ledger_path.read_text())
            ledger['attempts'][0]['status'] = 'running'
            ledger['run'] = None
            ledger_path.write_text(json.dumps(ledger))
            recovered = benchmark_cli.run_adapter(benchmark, experiment, root, root / 'output', adapter, [], 5)
            self.assertEqual(recovered['libraries'][0]['metrics']['elapsed_seconds'], 5)
            self.assertEqual(len(json.loads(ledger_path.read_text())['attempts']), 1)
            benchmark_cli.run_adapter(benchmark, experiment, root, root / 'output', adapter, [], 5, retry_failed=True)
            benchmark_cli.run_adapter(benchmark, experiment, root, root / 'output', adapter, [], 5, retry_failed=True)
            self.assertEqual(len(json.loads(ledger_path.read_text())['attempts']), 2)

    def test_committed_fictional_manifests_validate(self):
        benchmark = evaluation_contracts.read(DIRECTORY / 'fixtures/benchmark.json')
        experiment = evaluation_contracts.read(DIRECTORY / 'fixtures/experiment.json')
        result = evaluation_contracts.read(DIRECTORY / 'fixtures/result.json')
        self.assertEqual(scored(benchmark, experiment, result)['quality_evidence'], 'fictional_engineering_only')

    def test_engine_adapter_routes_actual_pipeline_tracks_and_isolates_frozen_requests(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            provider = root / 'provider'
            provider.write_text('fictional executable pin')
            model = root / 'model'
            model.mkdir()
            (model / 'config.json').write_text('{}')
            source = root / 'image.jpg'
            source.write_bytes(b'fictional source bytes')
            request = {'library_id': 'library', 'local_root': str(root), 'sources': [
                {'path': source.name, 'sha256': engine_adapter.sha(source)}],
                'selected_inputs': [engine_adapter.sha(source)], 'experiment': {
                    'track': 'fixed_input_extraction', 'ablation': 'baseline',
                    'budget_limits': {'total_timeout_seconds': 60, 'visual_max_seconds': 30},
                    'worker_sha256': engine_adapter.sha(provider), 'model_sha256': engine_adapter.model_pin(model)}}
            config = {'schema_version': 'atlas-engine-adapter-config-1', 'engine': str(provider),
                      'engine_sha256': engine_adapter.sha(provider), 'pipeline': {
                          'native_worker': str(provider), 'native_worker_sha256': engine_adapter.sha(provider),
                          'inference_worker': str(provider), 'inference_worker_sha256': engine_adapter.sha(provider),
                          'model': str(model), 'model_sha256': engine_adapter.model_pin(model), 'total_timeout_seconds': 60,
                          'visual_max_seconds': 30, 'sample_percent': 1, 'analysis_assets': str(root)},
                      'libraries': {'library': {'workspace_root': str(root / 'workspaces'),
                                               'archives': [{'path': str(source), 'sha256': engine_adapter.sha(source)}]}}}
            responses = [{'components': {}}, {'plan': {'state': 'checkpoint'}}, {'library_id': 'library',
                         'outcome': 'complete', 'metrics': {}, 'adapter': {}}]
            with patch.object(engine_adapter, 'execute', side_effect=copy.deepcopy(responses)) as execute:
                first = engine_adapter.run(config, h('config'), request)
                self.assertIn('prepare-evaluation-run', execute.call_args_list[0].args[0])
                pipeline = execute.call_args_list[1].args[0]
                self.assertIn('run-pilot', pipeline)
                self.assertEqual(pipeline[pipeline.index('--percent') + 1], '100')
                self.assertEqual(pipeline[pipeline.index('--stop-after') + 1], 'documents')
                self.assertEqual(pipeline[pipeline.index('--analysis-assets') + 1], str(root.resolve()))
                with zipfile.ZipFile(pipeline[-1]) as archive:
                    self.assertEqual(len(archive.namelist()), 1)
                    self.assertEqual(archive.read(archive.namelist()[0]), source.read_bytes())
                self.assertNotIn('--fixed-evidence', execute.call_args_list[2].args[0])
            with patch.object(engine_adapter, 'execute', side_effect=copy.deepcopy(responses)):
                resumed = engine_adapter.run(config, h('config'), request)
                self.assertTrue(resumed['adapter']['resumed_workspace'])
                self.assertEqual(first['adapter']['workspace'], resumed['adapter']['workspace'])
            request['experiment']['track'] = 'full_pipeline'
            with patch.object(engine_adapter, 'execute', side_effect=copy.deepcopy(responses)) as execute:
                full = engine_adapter.run(config, h('config'), request)
                command = execute.call_args_list[1].args[0]
                self.assertNotIn('--stop-after', command)
                self.assertEqual(command[-1], str(source.resolve()))
                self.assertNotEqual(first['adapter']['workspace'], full['adapter']['workspace'])
            config['pipeline']['inference_worker_sha256'] = h('changed')
            with patch.object(engine_adapter, 'execute') as execute:
                with self.assertRaises(ValueError):
                    engine_adapter.run(config, h('config'), request)
                execute.assert_not_called()

    def test_fixed_extraction_zip_is_deterministic_and_checks_bounds_and_source_escape(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'a.jpg').write_bytes(b'a')
            request = {'local_root': str(root), 'sources': [{'path': 'a.jpg', 'sha256': h('a')}],
                       'selected_inputs': [h('a')]}
            a = engine_adapter.selected_archive(request, root / 'a.zip', 1)
            b = engine_adapter.selected_archive(request, root / 'b.zip', 1)
            self.assertEqual(a.read_bytes(), b.read_bytes())
            with self.assertRaises(ValueError):
                engine_adapter.selected_archive(request, root / 'c.zip', 0)
            request['sources'][0]['path'] = '../outside.jpg'
            with self.assertRaises((OSError, ValueError)):
                engine_adapter.selected_archive(request, root / 'd.zip', 1)

    def test_equal_budget_comparison_requires_concrete_identical_allowances(self):
        benchmark, experiment, result = fixture()
        experiment['comparison_basis'] = 'equal_total_budget'
        baseline = scored(benchmark, experiment, result)
        decision = evaluation_scoring.compare(benchmark, experiment, experiment, baseline, baseline, 'system')
        self.assertTrue(any('concrete' in blocker for blocker in decision['blockers']))
        experiment['budget_limits'] = {'total_timeout_seconds': 60, 'visual_max_seconds': 30}
        candidate = copy.deepcopy(experiment)
        candidate['budget_limits']['total_timeout_seconds'] = 120
        with self.assertRaises(ValueError):
            evaluation_scoring.compare(benchmark, experiment, candidate, baseline, baseline, 'system')

    def test_cli_reports_missing_data_instead_of_empty_success(self):
        with tempfile.TemporaryDirectory() as directory:
            command = [sys.executable, str(DIRECTORY / 'benchmark.py'), 'validate', '--benchmark', str(Path(directory) / 'missing.json')]
            result = subprocess.run(command, capture_output=True, text=True)
            self.assertEqual(result.returncode, 1)
            self.assertIn('error:', result.stderr)


if __name__ == '__main__':
    unittest.main()
