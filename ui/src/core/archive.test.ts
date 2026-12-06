import { describe, expect, it } from "vitest";
import { archiveBaseName, archiveInfo, archiveOf, createFormatFor, isArchiveUrl, isBrowsableArchive, isDocumentContainer, opensAsFolder } from "./archive";

describe("archive names", () => {
  it("finds the archive a path lies in", () => {
    expect(archiveOf("C:\\x\\photos.zip\\2024\\a.jpg")).toBe("C:\\x\\photos.zip");
    expect(archiveOf("C:\\x\\photos.zip")).toBe("C:\\x\\photos.zip");
    expect(archiveOf("/home/m/src.tar.gz/src/main.rs")).toBe("/home/m/src.tar.gz");
    expect(archiveOf("/home/m/docs/a.txt")).toBeNull();
    expect(archiveOf("/var/log/syslog.gz")).toBeNull(); // one stream, not a folder
    expect(isBrowsableArchive("a.7z") && isBrowsableArchive("b.tar.zst") && !isBrowsableArchive("c.xz")).toBe(true);
  });

  it("detects formats and stems like the backend", () => {
    expect(archiveInfo("Photos.TAR.GZ")).toEqual({ format: "tarGz", stem: "Photos" });
    expect(archiveInfo("a.b.zip")).toEqual({ format: "zip", stem: "a.b" });
    expect(archiveInfo("log.gz")).toEqual({ format: "gz", stem: "log" });
    expect(archiveInfo(".zip")).toBeNull();
    expect(archiveInfo("notes.txt")).toBeNull();
  });
  it("picks the format to create from a typed name", () => {
    expect(createFormatFor("x.7z")).toBe("sevenZ");
    expect(createFormatFor("x.tgz")).toBe("tarGz");
    expect(createFormatFor("x.tar.xz")).toBeNull();
    expect(createFormatFor("x")).toBeNull();
  });
  it("names a new archive after its contents", () => {
    expect(archiveBaseName([{ name: "report.pdf", isDir: false }], "Docs")).toBe("report");
    expect(archiveBaseName([{ name: "Photos", isDir: true }], "Docs")).toBe("Photos");
    expect(archiveBaseName([{ name: "a", isDir: false }, { name: "b", isDir: false }], "Docs")).toBe("Docs");
  });
  it("knows RAR, ISO and zip containers like the backend", () => {
    expect(archiveInfo("film.part1.rar")).toEqual({ format: "rar", stem: "film.part1" });
    expect(archiveInfo("Ubuntu.ISO")).toEqual({ format: "iso", stem: "Ubuntu" });
    expect(archiveInfo("app.jar")).toEqual({ format: "zip", stem: "app" });
    expect(archiveInfo("comic.cbr")?.format).toBe("rar");
    expect(archiveOf("/m/lib.jar/META-INF/MANIFEST.MF")).toBe("/m/lib.jar");
    expect(archiveOf("/m/outer.zip/inner.tar.gz/bin")).toBe("/m/outer.zip");
    expect(opensAsFolder("app.apk") && opensAsFolder("disc.iso") && opensAsFolder("a.rar")).toBe(true);
    expect(opensAsFolder("Report.docx") || opensAsFolder("book.epub") || opensAsFolder("c.cbz")).toBe(false);
    expect(isDocumentContainer("Report.DOCX") && isBrowsableArchive("Report.docx")).toBe(true);
    expect(createFormatFor("report.docx")).toBeNull();
    expect(createFormatFor("x.rar")).toBeNull();
  });
  it("recognises archives on the web", () => {
    expect(isArchiveUrl("https://example.org/files/My%20Photos.zip?dl=1")).toBe(true);
    expect(isArchiveUrl("http://h/disc.iso")).toBe(true);
    expect(isArchiveUrl("https://example.org/page.html")).toBe(false);
    expect(isArchiveUrl("ftp://h/a.zip")).toBe(false);
    expect(isArchiveUrl("https://h/bad%zz.zip")).toBe(false);
    expect(isArchiveUrl("/home/a.zip")).toBe(false);
  });
});
