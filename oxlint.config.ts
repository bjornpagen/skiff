import { defineConfig } from 'oxlint';

export default defineConfig({
	plugins: ['eslint', 'typescript', 'unicorn', 'oxc', 'promise', 'import'],
	categories: {
		correctness: 'error',
		suspicious: 'error',
		perf: 'error',
	},
	env: {
		browser: true,
		es2022: true,
	},
	options: {
		typeAware: true,
		denyWarnings: true,
		reportUnusedDisableDirectives: 'error',
		respectEslintDisableDirectives: false,
	},
	ignorePatterns: [
		'target/**',
		'node_modules/**',
		'web/src/gen/**',
		'apple/**',
	],
	rules: {
		'eslint/eqeqeq': ['error', 'always'],
		'eslint/no-var': 'error',
		'eslint/prefer-const': ['error', { ignoreReadBeforeAssign: true }],
		'import/no-duplicates': 'error',
		'eslint/no-restricted-imports': [
			'error',
			{
				patterns: [
					{
						group: [
							'**/gen',
							'**/gen/**',
							'**/gen/*',
							'./gen',
							'./gen/*',
							'./gen/**',
							'../gen',
							'../gen/*',
							'../gen/**',
							'../../gen',
							'../../gen/*',
							'../../gen/**',
							'../../../gen',
							'../../../gen/*',
							'../../../gen/**',
						],
						message:
							'Import wire types and codecs from web/src/wire instead of generated files.',
					},
				],
			},
		],
		'oxc/no-accumulating-spread': 'error',
		'typescript/ban-ts-comment': [
			'error',
			{
				'ts-check': true,
				'ts-expect-error': true,
				'ts-ignore': true,
				'ts-nocheck': true,
			},
		],
		// TypeScript's noImplicitReturns + switch-exhaustiveness-check enforce
		// exhaustive returns accurately on discriminated unions.
		'typescript/consistent-return': 'off',
		'typescript/consistent-type-assertions': [
			'error',
			{
				assertionStyle: 'never',
			},
		],
		'typescript/no-deprecated': 'error',
		'typescript/no-explicit-any': 'error',
		'typescript/no-floating-promises': 'error',
		'typescript/no-inferrable-types': 'error',
		'typescript/no-misused-promises': 'error',
		'typescript/no-non-null-assertion': 'error',
		'typescript/no-unnecessary-boolean-literal-compare': 'error',
		'typescript/no-unnecessary-condition': 'error',
		'typescript/no-unnecessary-type-arguments': 'error',
		'typescript/no-unnecessary-type-constraint': 'error',
		'typescript/no-unnecessary-type-parameters': 'error',
		'typescript/no-unsafe-argument': 'error',
		'typescript/no-unsafe-assignment': 'error',
		'typescript/no-unsafe-call': 'error',
		'typescript/no-unsafe-enum-assignment': 'error',
		'typescript/no-unsafe-enum-comparison': 'error',
		'typescript/no-unsafe-function-type': 'error',
		'typescript/no-unsafe-member-access': 'error',
		'typescript/no-unsafe-return': 'error',
		'typescript/only-throw-error': 'error',
		'typescript/prefer-find': 'error',
		'typescript/prefer-includes': 'error',
		'typescript/prefer-nullish-coalescing': 'error',
		'typescript/prefer-optional-chain': 'error',
		'typescript/prefer-promise-reject-errors': 'error',
		'typescript/prefer-string-starts-ends-with': 'error',
		'typescript/restrict-plus-operands': 'error',
		'typescript/switch-exhaustiveness-check': [
			'error',
			{
				allowDefaultCaseForExhaustiveSwitch: false,
				considerDefaultExhaustiveForUnions: true,
			},
		],
		'typescript/use-unknown-in-catch-callback-variable': 'error',
		'unicorn/no-useless-switch-case': 'error',
		'unicorn/prefer-array-flat-map': 'error',
		'unicorn/prefer-node-protocol': 'error',
		'unicorn/prefer-number-properties': ['error', { checkInfinity: true }],
	},
	overrides: [
		{
			files: [
				'web/src/wire/**/*.ts',
				'web/src/wire.test.ts',
				'web/src/session.test.ts',
			],
			rules: {
				'eslint/no-restricted-imports': 'off',
			},
		},
	],
});
