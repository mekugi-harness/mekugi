// Proposed global in a Mekugi JS cell.
declare const fs: {
  readFile(path: string, encoding: "utf8"): Promise<string>;
  writeFile(
    path: string, data: string, options?: { flag?: "w" | "wx" }
  ): Promise<void>;
  rename(oldPath: string, newPath: string): Promise<void>;
  copyFile(src: string, dest: string): Promise<void>;
  rm(
    path: string, options?: { recursive?: boolean; force?: boolean }
  ): Promise<void>;
  mkdir(
    path: string, options: { recursive: true }
  ): Promise<string | undefined>;
  mkdir(path: string, options?: { recursive?: false }): Promise<void>;
  mkdir(
    path: string, options: { recursive?: boolean }
  ): Promise<string | undefined>;
  chmod(path: string, mode: string | number): Promise<void>;
};
