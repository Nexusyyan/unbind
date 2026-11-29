import { describe, expect, it } from "vitest";
import en from "./locales/en.json";
import zhCN from "./locales/zh-CN.json";
import { getDict, resolveLocale } from "./index";

function collectLeafKeys(obj: Record<string, unknown>, prefix = ""): string[] {
  const keys: string[] = [];
  for (const [k, v] of Object.entries(obj)) {
    const path = prefix ? `${prefix}.${k}` : k;
    if (v && typeof v === "object" && !Array.isArray(v)) {
      keys.push(...collectLeafKeys(v as Record<string, unknown>, path));
    } else {
      keys.push(path);
    }
  }
  return keys.sort();
}

describe("bilingual i18n dictionaries", () => {
  it("keeps en.json and zh-CN.json key trees strictly identical", () => {
    const enKeys = collectLeafKeys(en as unknown as Record<string, unknown>);
    const zhKeys = collectLeafKeys(zhCN as unknown as Record<string, unknown>);
    expect(zhKeys).toEqual(enKeys);
  });

  it("provides complete non-empty bilingual tray strings", () => {
    const enDict = getDict("en");
    const zhDict = getDict("zh-CN");

    for (const key of Object.keys(enDict.tray) as Array<keyof typeof enDict.tray>) {
      expect(enDict.tray[key].trim().length).toBeGreaterThan(0);
      expect(zhDict.tray[key].trim().length).toBeGreaterThan(0);
    }
    expect(enDict.tray.openMain).not.toEqual(zhDict.tray.openMain);
    expect(enDict.tray.devcache).not.toEqual(zhDict.tray.devcache);
    expect(enDict.tray.quit).not.toEqual(zhDict.tray.quit);
    expect(enDict.tray.tooltip).not.toEqual(zhDict.tray.tooltip);
  });

  it("provides complete non-empty bilingual devCache and macOS strings", () => {
    const enDict = getDict("en");
    const zhDict = getDict("zh-CN");

    expect(enDict.nav.devcache).not.toEqual(zhDict.nav.devcache);
    expect(enDict.nav.sourceDirectMac).not.toEqual(zhDict.nav.sourceDirectMac);
    expect(enDict.nav.sourceDirectWin).not.toEqual(zhDict.nav.sourceDirectWin);
    expect(enDict.nav.sourcePackageManagers).not.toEqual(zhDict.nav.sourcePackageManagers);
    expect(enDict.nav.toggleSources).not.toEqual(zhDict.nav.toggleSources);
    expect(enDict.nav.sourceAppStore.trim().length).toBeGreaterThan(0);
    expect(enDict.nav.sourceStoreWin.trim().length).toBeGreaterThan(0);
    expect(enDict.nav.sourceHomebrew.trim().length).toBeGreaterThan(0);
    expect(enDict.devCache.title).not.toEqual(zhDict.devCache.title);
    expect(enDict.devCache.cleanSelected).not.toEqual(zhDict.devCache.cleanSelected);
    expect(enDict.homebrew.upgradeAction).not.toEqual(zhDict.homebrew.upgradeAction);
    expect(enDict.backups.tabBackupsMac).not.toEqual(zhDict.backups.tabBackupsMac);
    expect(enDict.wizard.useTrashMac).not.toEqual(zhDict.wizard.useTrashMac);

    for (const key of Object.keys(enDict.devCache.desc) as Array<
      keyof typeof enDict.devCache.desc
    >) {
      expect(enDict.devCache.desc[key].trim().length).toBeGreaterThan(0);
      expect(zhDict.devCache.desc[key].trim().length).toBeGreaterThan(0);
    }
  });

  it("resolves explicit locales cleanly", () => {
    expect(resolveLocale("en")).toBe("en");
    expect(resolveLocale("zh-CN")).toBe("zh-CN");
  });
});
