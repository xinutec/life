// @ts-check
// ESLint flat config for the Angular frontend. Type-aware: typescript-eslint
// recommendedTypeChecked + stylisticTypeChecked (parserOptions.projectService)
// for usage bugs tsc/syntactic-lint miss (floating/misused promises, unsafe
// `any`, await-thenable), plus the Angular rules (forbid inline template:/styles:
// — the team's angular-external-template-style rule — and template a11y).
// It's fast so it runs as the normal lint in CI; `pnpm run lint`.

import angular from 'angular-eslint';
import tseslint from 'typescript-eslint';

export default tseslint.config(
  // An eslint-disable that disables nothing is dead debt; ESLint only warns by default.
  { linterOptions: { reportUnusedDisableDirectives: 'error' } },
  // A bare takeUntilDestroyed() throws outside an injection context (NG0203).
  {
    files: ['src/**/*.ts'],
    rules: { '@angular-eslint/no-implicit-take-until-destroyed': 'error' },
  },
  // ts-rs writes src/app/generated/ from the Rust types — don't lint generated code.
  { ignores: ['src/app/generated/**'] },
  {
    files: ['src/**/*.ts'],
    extends: [
      ...tseslint.configs.recommendedTypeChecked,
      ...tseslint.configs.stylisticTypeChecked,
      ...angular.configs.tsRecommended,
    ],
    languageOptions: {
      parserOptions: { projectService: true, tsconfigRootDir: import.meta.dirname },
    },
    processor: angular.processInlineTemplates,
    rules: {
      '@angular-eslint/component-max-inline-declarations': ['error', { template: 0, styles: 0 }],
      // `x as Shape` is a claim, not a check — and it is the one hole in the
      // otherwise-total protection against a value reaching the screen in the
      // wrong shape. dev-lint's DL-ANGULAR-STRINGIFIED-OBJECT types every
      // template expression honestly, so the only way to fool it is with a type
      // we manufactured ourselves. Narrow at the boundary instead.
      '@typescript-eslint/no-unsafe-type-assertion': 'error',
      '@typescript-eslint/no-empty-function': 'off',
    },
  },
  {
    // Test-host components in specs use tiny inline templates by necessity — an
    // external .html per throwaway host would be noise. The external-template
    // rule targets production components, not test scaffolding.
    files: ['src/**/*.spec.ts'],
    rules: {
      // A double asserted into the interface it stands in for is the whole
      // point of a double; getting it wrong fails a test, it never reaches a
      // user. App code stays strict.
      '@typescript-eslint/no-unsafe-type-assertion': 'off',
      '@angular-eslint/component-max-inline-declarations': 'off',
    },
  },
  {
    // The layout harness and its specs. Type-aware for no-floating-promises: a
    // `route.fulfill(...)` dropped inside a handler still mocks the request, so
    // the test passes without the fulfilment having finished.
    files: ['e2e/**/*.ts', 'playwright.config.ts'],
    extends: [...tseslint.configs.recommendedTypeChecked, ...tseslint.configs.stylisticTypeChecked],
    languageOptions: {
      parserOptions: { projectService: true, tsconfigRootDir: import.meta.dirname },
    },
    rules: {
      '@typescript-eslint/no-unsafe-type-assertion': 'error',
    },
  },
  {
    // The same exemption the src specs get: a test double asserted into its
    // interface can only fail a test.
    files: ['e2e/**/*.spec.ts'],
    rules: {
      '@typescript-eslint/no-unsafe-type-assertion': 'off',
      '@typescript-eslint/no-empty-function': 'off',
    },
  },
  {
    files: ['src/**/*.html'],
    extends: [...angular.configs.templateRecommended, ...angular.configs.templateAccessibility],
  },
);
