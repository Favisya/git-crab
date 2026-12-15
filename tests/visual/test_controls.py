import unittest

from controls import differences


class AccessibleControls(unittest.TestCase):
    def test_repeated_and_disabled_actions(self):
        button = {'role': 'button', 'name': 'Save', 'state': {}}
        disabled = button | {'state': {'disabled': True}}
        link = {'role': 'link', 'name': 'Save', 'state': {}}
        result = differences([button, button, link], [button, disabled])
        self.assertEqual(result['matching_role_and_name'], 2)
        self.assertEqual(result['matching_role_name_and_state'], 1)
        self.assertEqual(result['missing_role_and_name'], [{'role': 'link', 'name': 'Save', 'count': 1}])
        self.assertEqual(result['additional_role_and_name'], [])


if __name__ == '__main__':
    unittest.main()
