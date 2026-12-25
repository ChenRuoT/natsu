import { homeDir } from "../../../../platform/homeDir";
import { execChild, resolveFxBinary } from "../../core/child";
import {
  mergeFxCatalogModels,
  modelFromFxStatusOutput,
  modelsFromFxOutput,
} from "./fxProtocol";

export async function discoverFxModels(workingDirectory?: string) {
  const { path } = await resolveFxBinary();
  const cwd = workingDirectory ?? (await homeDir());
  const [modelsOutput, statusOutput] = await Promise.all([
    execChild(path, ["models", "--json"], cwd, "fx"),
    execChild(path, ["status", "--json"], cwd, "fx").catch(() => ""),
  ]);
  return mergeFxCatalogModels(
    modelsFromFxOutput(modelsOutput),
    modelFromFxStatusOutput(statusOutput),
  );
}
