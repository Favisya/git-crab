"""Compare CI Lint validation of regular expressions in Git-backed input declarations."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
from uuid import uuid4

from ci_deployments import wait_for
from run import PIN, api, git, disposable_server, smoke

LETTERS = r'^\p{L}+$'
DEFAULT_MISMATCH = 'default value does not match required RegEx pattern'
PROVIDED_MISMATCH = 'provided value does not match required RegEx pattern'
INVALID_REGEX = 'invalid regular expression'

# Input specification, optional supplied value, interpolated value, first error.
CASES = {
    'unicode_default': ({'regex': LETTERS, 'default': 'Été東京'}, None, 'Été東京', None),
    'unicode_explicit': ({'regex': LETTERS, 'default': 'Été東京'}, 'Δοκιμή', 'Δοκιμή', None),
    'wrong_explicit': ({'regex': LETTERS, 'default': 'Été東京'}, 'bad-1', None, PROVIDED_MISMATCH),
    'wrong_default': ({'regex': LETTERS, 'default': 'bad-1'}, None, None, DEFAULT_MISMATCH),
    'bad_default_first': ({'regex': LETTERS, 'default': 'bad-1'}, 'valid', None, DEFAULT_MISMATCH),
    'invalid_syntax_default': ({'regex': '[', 'default': 'valid'}, None, None, 'invalid regular expression'),
    'invalid_syntax_provided': ({'regex': '['}, 'valid', None, 'invalid regular expression'),
    'missing_required_first': ({'regex': '['}, None, None, 'required value has not been provided'),
    'null_default': ({'regex': '[', 'default': None}, None, '', None),
    'regex_on_number': (
        {'regex': '^12$', 'type': 'number', 'default': 12}, None, None,
        'RegEx validation can only be used with string inputs',
    ),
    'bad_number_first': (
        {'regex': '^12$', 'type': 'number', 'default': 'xx'}, None, None, 'default value is not a number',
    ),
    'wrong_pattern_type': (
        {'regex': 123, 'default': 'valid'}, None, None, 'header:spec:inputs:sample input regex should be a string',
    ),
    'empty_allowed': ({'regex': '^$', 'default': ''}, '', '', None),
}

# RE2 input regex, default value, and the expected first error.
DIALECT_CASES = {
    'ascii_digit': (r'^\d+$', '12', None),
    'unicode_digit': (r'^\d+$', '١٢', DEFAULT_MISMATCH),
    'non_ascii_digit_complement': (r'^\D+$', '١٢', None),
    'ascii_word': (r'^\w+$', 'f_9', None),
    'unicode_word': (r'^\w+$', '東京', DEFAULT_MISMATCH),
    'non_ascii_word_complement': (r'^\W+$', '東京', None),
    'ascii_space': (r'^\s+$', ' \t\r\n\f', None),
    'vertical_tab': (r'^\s+$', '\v', DEFAULT_MISMATCH),
    'nonbreaking_space': (r'^\s+$', '\u00a0', DEFAULT_MISMATCH),
    'non_ascii_space_complement': (r'^\S+$', '\v\u00a0', None),
    'class_digits': (r'^[\d]+$', '١٢', DEFAULT_MISMATCH),
    'class_complement': (r'^[\D]+$', '١٢', None),
    'class_mix': (r'^[a\d\p{L}]+$', '東京a3', None),
    'class_posix': (r'^[[:alpha:]\d]+$', 'abc3', None),
    'class_literal_ampersand': (r'^[a&&b]$', '&', None),
    'class_ampersand_members': (r'^[a&&b]$', 'a', None),
    'class_negated_ampersand': (r'^[^a&&b]$', '&', DEFAULT_MISMATCH),
    'class_ampersand_ascii_digits': (r'^[\d&&]$', '2', None),
    'class_ampersand_posix': (r'^[[:alpha:]&&]$', '&', None),
    'class_literal_tilde': (r'^[a~~b]$', '~', None),
    'class_negated_tilde': (r'^[^a~~b]$', '~', DEFAULT_MISMATCH),
    'class_tilde_with_range': (r'^[x-z~~~]$', '~', None),
    'class_double_hyphen_reversed_range': (r'^[a--b]$', 'b', INVALID_REGEX),
    'class_double_hyphen_at_end_reversed': (r'^[a--]$', 'a', INVALID_REGEX),
    'class_negated_double_hyphen_reversed': (r'^[^a--b]$', 'x', INVALID_REGEX),
    'class_range_ending_in_hyphen': (r'^[!--]$', "'", None),
    'class_range_starting_in_hyphen': (r'^[--a]$', '0', None),
    'class_double_hyphen_after_range': (r'^[a-z--b]$', '-', None),
    'class_double_hyphen_after_digit': (r'^[\d--x]$', '-', None),
    'class_double_hyphen_after_digit_range': (r'^[\d--x]$', '/', None),
    'class_double_hyphen_after_digit_outside': (r'^[\d--x]$', 'y', DEFAULT_MISMATCH),
    'class_double_hyphen_after_posix': (r'^[[:alpha:]--b]$', '-', None),
    'class_double_hyphen_after_negated_posix': (r'^[[:^alpha:]--b]$', 'y', DEFAULT_MISMATCH),
    'class_double_hyphen_after_invalid_posix': (r'^[[:bad:]--b]$', '-', INVALID_REGEX),
    'class_double_hyphen_after_class_reversed': (r'^[\d--!]$', '-', INVALID_REGEX),
    'class_double_hyphen_after_negated_class': (r'^[^\d--x]$', '/', DEFAULT_MISMATCH),
    'class_triple_hyphen_literal': (r'^[---]$', '-', None),
    'class_explicit_escaped_hyphens': (r'^[a\-\-b]$', '-', None),
    'class_shorthands_with_hyphen': (r'^[\d-\w]+$', '5', None),
    'literal_backslash': (r'^\\d$', r'\d', None),
    'escape_then_digit': (r'^\\\d$', r'\8', None),
    'ascii_word_boundary': (r'\bword\b', '東京word東京', None),
    'ascii_nonword_boundary': (r'^\B東京\B$', '東京', None),
    'class_word_boundary': (r'^[\b]$', '\b', INVALID_REGEX),
    'unicode_named_category': (r'^\p{L}+$', 'Été東京', None),
    'duplicate_capture_names': (r'^(?P<n>a)(?P<n>b)$', 'ab', None),
    'mixed_capture_name_syntax': (r'^(?<n>a)(?P<n>b)$', 'ab', None),
    'numeric_capture_name': (r'^(?<1>a)$', 'a', None),
    'digit_prefixed_capture_name': (r'^(?P<9x>a)$', 'a', None),
    'underscore_capture_name': (r'^(?P<_>a)$', 'a', None),
    'empty_capture_name': (r'^(?P<>a)$', 'a', INVALID_REGEX),
    'hyphenated_capture_name': (r'^(?P<a-b>a)$', 'a', INVALID_REGEX),
    'named_backreference': (r'^(?P<n>a)\k<n>$', 'aa', INVALID_REGEX),
    'numeric_capture_with_open_quote': (r'^(?<1>a)\Q.b', 'a.b', None),
    'unicode_property_ascii_alias': (r'^\p{ASCII}+$', 'A', INVALID_REGEX),
    'unicode_property_ascii_alias_in_class': (r'^[\p{ascii}]$', 'A', INVALID_REGEX),
    'unicode_property_letter_alias': (r'^\p{Letter}+$', 'A', INVALID_REGEX),
    'unicode_property_letter_alias_complement': (r'^\P{letter}$', '1', INVALID_REGEX),
    'literal_property_alias': (r'^\\p\{Letter\}$', r'\p{Letter}', None),
    'unicode_property_any': (r'^\p{Any}$', 'A', None),
    'posix_ascii_class': (r'^[[:ascii:]]$', 'A', None),
    'unicode_caret_excludes_letters': (r'^\p{^L}$', 'É', DEFAULT_MISMATCH),
    'unicode_caret_accepts_digits': (r'^\p{^L}$', '7', None),
    'unicode_double_negation_accepts_letter': (r'^\P{^L}$', 'É', None),
    'unicode_double_negation_excludes_digit': (r'^\P{^L}$', '7', DEFAULT_MISMATCH),
    'unicode_negated_category_in_class': (r'^[\p{^Nd}]$', 'A', None),
    'unicode_negated_any_category': (r'^\p{^Any}$', 'A', DEFAULT_MISMATCH),
    'unicode_negated_unsupported_alias': (r'^\p{^Letter}$', 'A', INVALID_REGEX),
    'unicode_negated_unassigned_category': (r'^\p{^Cn}$', 'A', INVALID_REGEX),
    'unicode_caret_property_literal': (r'^\\p\{\^L\}$', r'\p{^L}', None),
    'unicode_surrogate_category_empty': (r'^\p{Cs}$', 'A', DEFAULT_MISMATCH),
    'unicode_surrogate_category_zero_repeats': (r'^\p{Cs}*$', '', None),
    'unicode_surrogate_category_in_class': (r'^[\p{Cs}A]$', 'A', None),
    'unicode_surrogate_complement_matches_scalar': (r'^\P{Cs}$', '𐐷', None),
    'unicode_surrogate_complement_rejects_mid_byte': (r'^\C\P{Cs}$', 'é', DEFAULT_MISMATCH),
    'unicode_surrogate_caret_matches_scalar': (r'^\p{^Cs}$', 'É', None),
    'unicode_surrogate_double_negation_empty': (r'^\P{^Cs}$', 'É', DEFAULT_MISMATCH),
    'unicode_greek_caret_matches_latin': (r'^\p{^Greek}$', 'É', None),
    'unicode_greek_caret_rejects_greek': (r'^\p{^Greek}$', 'Α', DEFAULT_MISMATCH),
    'unicode_greek_double_negation': (r'^\P{^Greek}$', 'Α', None),
    'unicode_greek_noncanonical_alias': (r'^\p{^Grek}$', 'É', INVALID_REGEX),
    'unicode_named_script': (r'^\p{Greek}+$', 'Αθήνα', None),
    'quoted_literal': (r'^\Qa.b[]?\E$', 'a.b[]?', None),
    'quoted_empty': (r'^\Q\E$', '', None),
    'quoted_backslashes': (r'^\Qa\d\\b\E$', r'a\d\\b', None),
    'open_quote_without_group': (r'^\Qa.b', 'a.b', DEFAULT_MISMATCH),
    'open_quote_with_group': (r'^(a)\Q.b', 'a.b', None),
    'escaped_quote': (r'^\\Q\.\*$', r'\Q.*', None),
    'quoted_inside_class': (r'^[\Q!\E]+$', '!', INVALID_REGEX),
    'quoted_end_without_start': (r'^a\Eb$', 'ab', INVALID_REGEX),
    'unicode_case_fold': (r'(?i)^\w+$', 'Kſ', None),
    'octal_escape': (r'^\141$', 'a', None),
    'short_octal_escape': (r'^\12$', '\n', None),
    'invalid_backreference': (r'^\1$', '\x01', INVALID_REGEX),
    'literal_left_bracket': (r'^[[]$', '[', None),
    'literal_bracket_and_ascii_digits': (r'^[[\d]$', '[', None),
    'ASCII_byte_match': (r'^\C$', 'a', None),
    'UTF8_byte_match': (r'^\C$', 'é', DEFAULT_MISMATCH),
    'UTF8_two_bytes': (r'^\C\C$', 'é', None),
    'repeat_over_limit': (r'^a{1001}$', 'a', INVALID_REGEX),
    'unsupported_verbose_flag': (r'(?x)^a $', 'a', INVALID_REGEX),
    'unsupported_possessive_quantifier': (r'^a++$', 'a', INVALID_REGEX),
    'unsupported_possessive_repeat': (r'^a{2}+$', 'aa', INVALID_REGEX),
    'unsupported_unicode_escape': (r'^\u0041$', 'A', INVALID_REGEX),
    'unsupported_unicode_property_assignment': (r'^\p{script=Greek}+$', 'Α', INVALID_REGEX),
}

MULTI_INPUT_CASES = {
    'unknown_arguments_and_required_input': (
        {'foo': None}, {'test': 'bar', 'gitlab': '1'},
        'unknown input arguments: test, gitlab, `foo` input: required value has not been provided',
    ),
    'first_three_input_errors': (
        {'required': None, 'enabled': {'type': 'boolean'},
         'count': {'type': 'number'}, 'after_limit': None},
        {'enabled': 'invalid', 'count': 'invalid'},
        '`required` input: required value has not been provided, '
        '`enabled` input: provided value is not a boolean, '
        '`count` input: provided value is not a number',
    ),
}


def exercise(root, env, base, actor, token, cleanup_project):
    def call(path, method='GET', payload=None, expected=200):
        status, result = api(base, token, path, method, payload)
        assert status == expected, (method, path, status, expected)
        return result

    with ExitStack() as cleanup:
        project = call('/projects', 'POST', {
            'name': 'ci-input-regex-' + uuid4().hex[:8], 'default_branch': 'main',
            'initialize_with_readme': True, 'auto_devops_enabled': False, 'visibility': 'private',
        }, 201)
        scope = f"/projects/{project['id']}"
        if cleanup_project:
            cleanup.callback(call, scope, 'DELETE', expected=202)

        work = root / 'fixture'
        smoke.git(env, 'init', '-b', 'regex-fixtures', work)
        cases = CASES | {
            name: ({'regex': pattern, 'default': value}, None, '', reason)
            for name, (pattern, value, reason) in DIALECT_CASES.items()
        }
        fixtures = {name: {'sample': spec} for name, (spec, *_) in cases.items()}
        fixtures.update({name: specs for name, (specs, *_) in MULTI_INPUT_CASES.items()})
        for name, specs in fixtures.items():
            header = json.dumps({'spec': {'inputs': specs}}, ensure_ascii=False)
            # Keep whitespace and controls in dialect-test values out of job names.
            job = 'check-$[[ inputs.sample ]]' if name in CASES else 'check-'
            (work / (name + '.yml')).write_text(
                header + f"\n---\n'{job}':\n  script: echo named\n"
            )
        smoke.git(env, 'add', '.', cwd=work)
        smoke.git(env, '-c', 'user.name=Regex QA', '-c', 'user.email=qa@example.invalid',
                  'commit', '-m', 'CI input regex fixtures [skip ci]', cwd=work)
        revision = git(work, 'rev-parse', 'HEAD')
        smoke.git(env, 'push', '-o', 'ci.skip', base + '/' + project['path_with_namespace'] + '.git',
                  'HEAD:refs/heads/regex-fixtures', credentials=smoke.auth(actor, token), cwd=work)
        wait_for(lambda: api(base, token, scope + '/repository/branches/regex-fixtures')[0] == 200,
                 'pushed regex fixture branch')

        def lint(name, supplied):
            file = name + '.yml'
            declaration = {'local': file}
            if supplied is not None:
                declaration['inputs'] = supplied
            result = call(scope + '/ci/lint', 'POST', {
                'content': json.dumps({'include': declaration, 'base': {'script': 'echo base'}}),
                'ref': 'refs/heads/regex-fixtures', 'dry_run': True, 'include_jobs': True,
            })
            if not result['valid']:
                assert not result['jobs'] and len(result['errors']) == 1, result
                # Both servers identify the included file using different prefixes.
                error = result['errors'][0]
                for prefix in (f'`{file}`: ', f'CI configuration {file}: '):
                    if error.startswith(prefix):
                        return error.removeprefix(prefix)
                raise AssertionError(error)
            assert not result['errors'], result
            return sorted(job['name'] for job in result['jobs'])

        report = {}
        for name, (_, supplied, value, reason) in cases.items():
            observed = lint(name, None if supplied is None else {'sample': supplied})
            if reason is None:
                expected = ['base', 'check-' + value]
            elif name == 'wrong_pattern_type':
                expected = reason
            else:
                expected = f'`sample` input: {reason}'
            if name == 'bad_number_first' and isinstance(observed, str):
                # GitLab can also report the regex restriction after the type error.
                observed = observed.split(', `sample` input: ', 1)[0]
            assert observed == expected, (name, observed, expected)
            report[name] = observed
        for name, (_, supplied, expected) in MULTI_INPUT_CASES.items():
            observed = lint(name, supplied)
            assert observed == expected, (name, observed, expected)
            report[name] = observed
        assert call(scope + '/pipelines?sha=' + revision) == [], 'lint created a pipeline'
        return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='Disposable stock CE with QA_USERNAME and QA_TOKEN')
    parser.add_argument('--upstream', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    assert git(args.upstream, 'rev-parse', 'HEAD') == PIN
    with disposable_server(args.base, prefix='ci-input-regex-') as (root, env, base, actor, token):
        observed = exercise(root, env, base, actor, token, args.base is not None)
    args.output.write_text(json.dumps(observed, indent=2, ensure_ascii=False) + '\n')
    print('PASS: input regex validation and diagnostics with Git-backed includes')
