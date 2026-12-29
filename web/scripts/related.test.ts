import { describe, expect, test } from "bun:test";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { relatedDomTests } from "./related";

describe("relatedDomTests", () => {
  test("selects direct and transitive *.test.tsx importers ordered by distance and capped", () => {
    const dir = mkdtempSync(join(tmpdir(), "vt-related-"));
    try {
      mkdirSync(join(dir, "src/ui"), { recursive: true });
      writeFileSync(join(dir, "src/ui/Leaf.tsx"), "export const Leaf = () => null;\n");
      writeFileSync(join(dir, "src/ui/Parent.tsx"), 'import { Leaf } from "./Leaf";\nexport const Parent = () => Leaf();\n');
      writeFileSync(join(dir, "src/ui/leaf.test.tsx"), 'import { Leaf } from "./Leaf";\nvoid Leaf;\n');
      writeFileSync(join(dir, "src/ui/parent.test.tsx"), 'import { Parent } from "./Parent";\nvoid Parent;\n');
      writeFileSync(join(dir, "src/ui/other.test.tsx"), "export {};\n");

      const res = relatedDomTests(dir, ["src/ui/Leaf.tsx"], 8);
      expect(res.selected).toEqual(["src/ui/leaf.test.tsx", "src/ui/parent.test.tsx"]);
      expect(res.total).toBe(2);

      const capped = relatedDomTests(dir, ["src/ui/Leaf.tsx"], 1);
      expect(capped.selected).toEqual(["src/ui/leaf.test.tsx"]);
      expect(capped.total).toBe(2);

      const direct = relatedDomTests(dir, ["src/ui/other.test.tsx", "src/ui/Leaf.tsx"], 2);
      expect(direct.selected).toEqual(["src/ui/other.test.tsx", "src/ui/leaf.test.tsx"]);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
