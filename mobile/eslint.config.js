// https://docs.expo.dev/guides/using-eslint/
const { defineConfig } = require('eslint/config');
const expoConfig = require("eslint-config-expo/flat");
const noFixedHeightTextContainer = require("./eslint-rules/no-fixed-height-text-container");

module.exports = defineConfig([
  expoConfig,
  {
    files: ["src/**/*.{ts,tsx}"],
    plugins: {
      "natsu-a11y": {
        rules: {
          "no-fixed-height-text-container": noFixedHeightTextContainer,
        },
      },
    },
    rules: {
      "natsu-a11y/no-fixed-height-text-container": "error",
    },
  },
  {
    ignores: ["dist/*"],
  }
]);
