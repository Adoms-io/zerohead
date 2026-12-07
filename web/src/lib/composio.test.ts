import { describe, expect, it } from "vitest";
import {
  canChangeComposioKey,
  describeAccountStatus,
  describeMonthlyCalls,
  hasNewerVersion,
  toolkitNeedsApiKey,
} from "./composio";

describe("composio helpers", () => {
  it("describes each account status in plain words", () => {
    expect(describeAccountStatus("active")).toBe("Connected");
    expect(describeAccountStatus("pending")).toBe("Waiting for sign-in");
    expect(describeAccountStatus("expired")).toBe("Sign-in expired");
    expect(describeAccountStatus("failed")).toBe("Sign-in not finished");
    expect(describeAccountStatus("disconnected")).toBe("Disconnected");
  });

  it("detects when a newer pinned version is available", () => {
    expect(hasNewerVersion("20260101_00", "20260201_00")).toBe(true);
    expect(hasNewerVersion("20260101_00", "20260101_00")).toBe(false);
    expect(hasNewerVersion("20260101_00", null)).toBe(false);
    expect(hasNewerVersion("20260101_00", undefined)).toBe(false);
  });

  it("formats monthly Composio call counts cleanly", () => {
    expect(describeMonthlyCalls(0)).toBe("No Composio calls this month");
    expect(describeMonthlyCalls(1)).toBe("1 Composio call this month");
    expect(describeMonthlyCalls(42)).toBe("42 Composio calls this month");
  });

  it("only allows changing the install Composio key on the local computer", () => {
    expect(canChangeComposioKey({ hosted: false, isRemote: false })).toBe(true);
    expect(canChangeComposioKey({ hosted: true, isRemote: false })).toBe(false);
    expect(canChangeComposioKey({ hosted: false, isRemote: true })).toBe(false);
  });

  it("identifies API-key toolkits vs OAuth toolkits", () => {
    expect(
      toolkitNeedsApiKey({
        slug: "gmail",
        name: "Gmail",
        description: "",
        auth_schemes: ["OAUTH2"],
        managed_auth_schemes: ["OAUTH2"],
        featured: true,
      }),
    ).toBe(false);
    expect(
      toolkitNeedsApiKey({
        slug: "serpapi",
        name: "SerpApi",
        description: "",
        auth_schemes: ["API_KEY"],
        managed_auth_schemes: [],
        featured: false,
      }),
    ).toBe(true);
  });
});
