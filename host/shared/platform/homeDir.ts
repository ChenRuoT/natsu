import { homedir } from "node:os";

export async function homeDir(): Promise<string> {
  return homedir();
}
