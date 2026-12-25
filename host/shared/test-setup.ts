// Tests assert the English text, so do not follow the machine's language.
Object.defineProperty(globalThis.navigator, "language", {
  value: "en-US",
  configurable: true,
});
