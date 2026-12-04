#!/usr/bin/env python3
"""Check the production observation schema against the pinned XGrammar runtime.

Uses an ASCII test vocabulary; no model weights or Metal session are loaded.
"""
import json
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
with tempfile.TemporaryDirectory(prefix='grammar-check-', dir=ROOT / '.local') as directory:
    tmp = Path(directory)
    (tmp / 'context.json').write_text(json.dumps({'faces': [], 'ocr': []}))
    contract = json.loads(subprocess.run([
        str(ROOT / 'target/release/library-atlas'), '--work', str(tmp / 'run'),
        'observation-contract', '--context', str(tmp / 'context.json')],
        capture_output=True, text=True, check=True).stdout)
    (tmp / 'schema.json').write_text(json.dumps(contract['schema'], sort_keys=True))
    source = r'''
#include "xgrammar_c.h"
#include <fstream>
#include <iostream>
#include <iterator>
#include <stdexcept>
#include <string>
#include <vector>
void check(XGStatus status) {
    if (status != XG_OK) throw std::runtime_error(xg_last_error_message());
}
int main(int argc, char** argv) {
    if (argc != 2) return 2;
    std::vector<std::string> vocab;
    for (int c=32;c<127;c++) vocab.push_back(std::string(1,char(c)));
    vocab.push_back("<eos>");
    std::vector<const char*> strings;
    for (const auto& s:vocab) strings.push_back(s.c_str());
    const int32_t eos=95;
    XGTokenizerInfo* tokenizer=nullptr; XGGrammarCompiler* compiler=nullptr;
    XGCompiledGrammar* grammar=nullptr;
    check(xg_tokenizer_info_new(strings.data(),strings.size(),XG_VOCAB_TYPE_RAW,&eos,1,&tokenizer));
    check(xg_grammar_compiler_new(tokenizer,&compiler));
    std::ifstream input(argv[1]);
    std::string schema((std::istreambuf_iterator<char>(input)),std::istreambuf_iterator<char>());
    check(xg_compile_json_schema(compiler,schema.c_str(),&grammar));
    std::string line;
    while (std::getline(std::cin,line)) {
        XGMatcher* matcher=nullptr;check(xg_matcher_new(grammar,&matcher));
        bool accepted=true;
        for (unsigned char c:line) {
            if (c<32 || c>126 || xg_matcher_accept_token(matcher,c-32)!=XG_OK) {accepted=false;break;}
        }
        if (accepted) accepted=xg_matcher_accept_token(matcher,eos)==XG_OK;
        std::cout<<(accepted?"accept":"reject")<<std::endl;
        xg_matcher_free(matcher);
    }
    xg_compiled_grammar_free(grammar);xg_grammar_compiler_free(compiler);xg_tokenizer_info_free(tokenizer);
}
'''
    (tmp / 'check.cpp').write_text(source)
    include = ROOT / 'worker/.build/checkouts/mlx-swift-lm/Libraries/MLXCXGrammar/include'
    product = ROOT / '.local/xcode/Build/Products/Release/MLXCXGrammar.o'
    subprocess.run(['clang++', '-std=c++17', '-O2', '-I', str(include),
                    str(tmp / 'check.cpp'), str(product), '-o', str(tmp / 'check')], check=True)
    cases = [
        ('document', 'text_dominant', False, True),
        ('document', 'text_dominant', True, False),
        ('document', 'single_scene', True, False),
        ('photograph', 'text_dominant', False, False),
        ('photograph', 'single_scene', True, True),
        ('screenshot', 'text_dominant', False, True),
    ]
    lines = []
    for medium, layout, visible, _ in cases:
        lines.append(json.dumps(dict(documentary=[], layout=layout, medium=medium,
                                    uncertainties=[], visible=[dict(detail='A window grid', face_id=None,
                                                                   subject='Building')] if visible else []), sort_keys=True))
    schema_cases = [(dict(json.loads(line), scene_context={'settings': []}), case[3]) for line, case in zip(lines, cases)]
    ordinary = dict(documentary=[], layout='single_scene', medium='photograph', uncertainties=[],
                    visible=[dict(subject='Room', detail='Desks and a chalkboard', face_id=None)])
    for support in ['clear', 'suggestive', 'negated']:
        schema_cases.append((dict(ordinary, scene_context={'settings':[dict(kind='classroom',support=support,visible_refs=[0],ocr_refs=[])]}), True))
    schema_cases += [
        (ordinary, False),
        (dict(ordinary, scene_context={'settings':[dict(kind='your_home',support='clear',visible_refs=[0],ocr_refs=[])]}), False),
        (dict(json.loads(lines[0]), scene_context={'settings':[dict(kind='classroom',support='clear',visible_refs=[0],ocr_refs=[])]}), False),
        (dict(ordinary, scene_context={'settings':[dict(kind='classroom',support='certain',visible_refs=[0],ocr_refs=[])]}), False),
    ]
    checked = subprocess.run([str(tmp / 'check'), str(tmp / 'schema.json')],
                             input='\n'.join(json.dumps(body, sort_keys=True) for body, _ in schema_cases)+'\n',
                             capture_output=True, text=True, check=True)
    expected = ['accept' if valid else 'reject' for _, valid in schema_cases]
    assert checked.stdout.splitlines() == expected, dict(actual=checked.stdout, expected=expected, errors=checked.stderr)
    print(json.dumps(dict(passed=True, policy='atlas-context-workflow-2', cases=len(schema_cases), contract=contract['version'])))
