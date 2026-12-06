import { describe, expect, it } from "vitest";
import { joinPullRequestMessage, pullRequestLabel, sortPullRequests, splitPullRequestMessage } from "./gitPullRequests";

describe("pull request message", () => {
  it("round-trips title and description", () => {
    const text = joinPullRequestMessage(" Add things ", "- one\n- two\n");
    expect(text).toBe("Add things\n\n- one\n- two");
    expect(splitPullRequestMessage(text)).toEqual({ title: "Add things", body: "- one\n- two" });
  });
  it("skips leading blank lines and keeps a title alone", () => {
    expect(splitPullRequestMessage("\n\r\n  Title  \r\nBody")).toEqual({ title: "Title", body: "Body" });
    expect(joinPullRequestMessage("Only", "  ")).toBe("Only");
    expect(splitPullRequestMessage("   \n ")).toEqual({ title: "", body: "" });
  });
});

describe("listed pull requests", () => {
  it("labels by provider and puts open ones first", () => {
    const items = [
      { number: 3, title: "Old", state: "merged", url: "u3" },
      { number: 9, title: "Wip", state: "draft", url: "u9" },
      { number: 7, title: "Now", state: "open", url: "u7" },
      { number: 8, title: "Newer", state: "open", url: "u8" },
    ];
    expect(sortPullRequests(items).map((item) => item.number)).toEqual([8, 7, 9, 3]);
    expect(pullRequestLabel(items[2], "github")).toBe("#7 Now · open");
    expect(pullRequestLabel(items[2], "gitlab")).toBe("!7 Now · open");
  });
});
