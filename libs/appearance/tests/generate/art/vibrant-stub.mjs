// Stands in for node-vibrant/browser: runs node-vibrant's own pipeline on
// pixels the generator hands over, keyed by the "URL".
// The same pipeline node-vibrant/browser registers (node-vibrant/dist/esm/pipeline).
import { MMCQ } from "@vibrant/quantizer-mmcq";
import { DefaultGenerator } from "@vibrant/generator-default";
import { BasicPipeline } from "@vibrant/core";
const pipeline = new BasicPipeline().filter.register(
  "default",
  (r, g, b, a) => a >= 125 && !(r > 250 && g > 250 && b > 250),
).quantizer.register("mmcq", MMCQ).generator.register("default", DefaultGenerator);
export const images = new Map();
export const Vibrant = {
  from(url) {
    return {
      async getPalette() {
        const data = images.get(url);
        const result = await pipeline.process(
          { data: new Uint8ClampedArray(data.pixels), width: data.width, height: data.height },
          { filters: ["default"], quantizer: { name: "mmcq", options: { colorCount: 64 } }, generators: ["default"] },
        );
        return result.palettes.default;
      },
    };
  },
};
