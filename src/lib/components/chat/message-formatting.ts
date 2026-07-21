export type TextFormat = "bold" | "italic" | "underline" | "strikethrough";

export type RichTextSegment = {
  text: string;
  bold: boolean;
  italic: boolean;
  underline: boolean;
  strikethrough: boolean;
};

export type FormattedDraft = {
  text: string;
  selectionStart: number;
  selectionEnd: number;
};

const markerForFormat: Record<TextFormat, string> = {
  bold: "**",
  italic: "_",
  underline: "__",
  strikethrough: "~~"
};

const formatsByLongestMarker: [TextFormat, string][] = [
  ["bold", markerForFormat.bold],
  ["underline", markerForFormat.underline],
  ["strikethrough", markerForFormat.strikethrough],
  ["italic", markerForFormat.italic]
];

/** Returns the durable text marker used for one inline format. */
export function markerFor(format: TextFormat): string {
  return markerForFormat[format];
}

/**
 * Wraps a selection in a portable inline marker, or removes the marker when
 * the selection is already formatted. Empty selections leave the caret inside
 * a new marker pair so the next typed text receives the selected format.
 */
export function toggleTextFormat(
  text: string,
  selectionStart: number,
  selectionEnd: number,
  format: TextFormat
): FormattedDraft {
  const marker = markerFor(format);
  const markerLength = marker.length;
  const start = Math.min(selectionStart, selectionEnd);
  const end = Math.max(selectionStart, selectionEnd);
  const containsMarkers = end - start >= markerLength * 2
    && text.slice(start, start + markerLength) === marker
    && text.slice(end - markerLength, end) === marker;
  const isSurrounded = start >= markerLength
    && text.slice(start - markerLength, start) === marker
    && text.slice(end, end + markerLength) === marker;

  if (containsMarkers) {
    return {
      text: `${text.slice(0, start)}${text.slice(start + markerLength, end - markerLength)}${text.slice(end)}`,
      selectionStart: start,
      selectionEnd: end - markerLength * 2
    };
  }

  if (isSurrounded) {
    return {
      text: `${text.slice(0, start - markerLength)}${text.slice(start, end)}${text.slice(end + markerLength)}`,
      selectionStart: start - markerLength,
      selectionEnd: end - markerLength
    };
  }

  return {
    text: `${text.slice(0, start)}${marker}${text.slice(start, end)}${marker}${text.slice(end)}`,
    selectionStart: start + markerLength,
    selectionEnd: end + markerLength
  };
}

/** Indicates whether the current selection sits inside a format marker pair. */
export function isTextFormatActive(
  text: string,
  selectionStart: number,
  selectionEnd: number,
  format: TextFormat
): boolean {
  const marker = markerFor(format);
  const markerLength = marker.length;
  const start = Math.min(selectionStart, selectionEnd);
  const end = Math.max(selectionStart, selectionEnd);
  return (start >= markerLength
      && text.slice(start - markerLength, start) === marker
      && text.slice(end, end + markerLength) === marker)
    || (end - start >= markerLength * 2
      && text.slice(start, start + markerLength) === marker
      && text.slice(end - markerLength, end) === marker);
}

/**
 * Safely turns Swack's lightweight inline markers into style segments. This
 * stays deliberately small: messages remain text, are never interpreted as
 * HTML, and can still be read by clients that do not render formatting.
 */
export function richTextSegments(
  text: string,
  inherited: Omit<RichTextSegment, "text"> = {
    bold: false,
    italic: false,
    underline: false,
    strikethrough: false
  }
): RichTextSegment[] {
  const segments: RichTextSegment[] = [];
  let textStart = 0;
  let index = 0;

  function append(value: string, styles: Omit<RichTextSegment, "text">) {
    if (!value) return;
    const previous = segments.at(-1);
    if (previous
      && previous.bold === styles.bold
      && previous.italic === styles.italic
      && previous.underline === styles.underline
      && previous.strikethrough === styles.strikethrough) {
      previous.text += value;
      return;
    }
    segments.push({ text: value, ...styles });
  }

  while (index < text.length) {
    const matchingFormat = formatsByLongestMarker.find(([, marker]) => text.startsWith(marker, index));
    if (!matchingFormat) {
      index += 1;
      continue;
    }

    const [format, marker] = matchingFormat;
    const closingIndex = text.indexOf(marker, index + marker.length);
    if (closingIndex < 0) {
      index += marker.length;
      continue;
    }

    append(text.slice(textStart, index), inherited);
    const nestedStyles = { ...inherited, [format]: true };
    for (const segment of richTextSegments(text.slice(index + marker.length, closingIndex), nestedStyles)) {
      append(segment.text, segment);
    }
    index = closingIndex + marker.length;
    textStart = index;
  }

  append(text.slice(textStart), inherited);
  return segments;
}
