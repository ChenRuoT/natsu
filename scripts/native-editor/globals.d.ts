export {};

declare global {
  var natsuFormat: (
    path: string,
    source: string,
    cursorOffset: number,
  ) => Promise<string>;
  var natsuAnalyze: (
    path: string,
    source: string,
    original: string | null,
  ) => Promise<string>;
  var natsuComplete: (
    path: string,
    source: string,
    pos: number,
    explicit: boolean,
  ) => Promise<string>;
  var natsuEmmet: (
    path: string,
    source: string,
    pos: number,
  ) => Promise<string>;
  var natsuSearch: (
    source: string,
    query: string,
    replacement: string,
    caseSensitive: boolean,
    wholeWord: boolean,
    regexp: boolean,
  ) => string;
  var natsuChunkAction: (
    original: string,
    current: string,
    pos: number,
    start: number,
    end: number,
    stage: boolean,
  ) => string;
}
