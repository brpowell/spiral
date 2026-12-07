declare module "postcss-prefix-selector" {
  import type { PluginCreator } from "postcss";

  interface PrefixSelectorOptions {
    prefix: string;
    exclude?: ReadonlyArray<string | RegExp>;
    ignoreFiles?: ReadonlyArray<string | RegExp>;
    includeFiles?: ReadonlyArray<string | RegExp>;
    skipGlobalSelectors?: boolean;
    transform?: (
      prefix: string,
      selector: string,
      prefixedSelector: string,
      filePath: string | undefined,
      rule: unknown,
    ) => string;
  }

  const prefixSelector: PluginCreator<PrefixSelectorOptions>;
  export default prefixSelector;
}
