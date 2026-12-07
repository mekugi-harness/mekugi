type Utf8Encoding = "utf8" | "utf-8";

declare const fs: {
  readFile(
    path: string, options: Utf8Encoding | { encoding: Utf8Encoding }
  ): Promise<string>;
  writeFile(
    path: string,
    data: string,
    options?: Utf8Encoding | { encoding?: Utf8Encoding | null; flag?: "w" | "wx" } | null
  ): Promise<void>;
  rename(oldPath: string, newPath: string): Promise<void>;
  copyFile(src: string, dest: string): Promise<void>;
  rm(
    path: string, options?: { recursive?: boolean; force?: boolean }
  ): Promise<void>;
  mkdir(
    path: string, options: { recursive: true }
  ): Promise<string | undefined>;
  mkdir(path: string, options?: { recursive?: false } | null): Promise<void>;
  mkdir(
    path: string, options: { recursive?: boolean } | null
  ): Promise<string | undefined>;
  chmod(path: string, mode: string | number): Promise<void>;
};
