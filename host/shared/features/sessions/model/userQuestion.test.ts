import { describe, expect, it } from "vitest";
import {
  CUSTOM_OPTION_ID,
  questionPromptTitle,
  questionsFromUnknown,
  selectedAnswerLabels,
} from "./userQuestion";

describe("questionsFromUnknown", () => {
  it("parses Claude-style AskUserQuestion input", () => {
    const questions = questionsFromUnknown({
      questions: [
        {
          header: "Format",
          question: "How should I format the output?",
          multiSelect: false,
          options: [
            { label: "Summary", description: "Brief overview" },
            { label: "Detailed", description: "Full explanation" },
          ],
        },
        {
          header: "Sections",
          question: "Which sections should I include?",
          multiSelect: true,
          options: [
            { label: "Introduction" },
            { label: "Conclusion" },
          ],
        },
      ],
    });
    expect(questions).toHaveLength(2);
    expect(questions[0]).toMatchObject({
      prompt: "How should I format the output?",
      header: "Format",
      multiSelect: false,
      allowCustom: true,
    });
    expect(questions[1]?.multiSelect).toBe(true);
    expect(questionPromptTitle(questions)).toBe("Format");
  });

  it("parses Cursor-style ask_question params without adding Other", () => {
    const questions = questionsFromUnknown({
      title: "Need input",
      questions: [
        {
          id: "q1",
          prompt: "Which mode should I use?",
          allowMultiple: true,
          options: [
            { id: "agent", label: "Agent" },
            { id: "plan", label: "Plan" },
          ],
        },
      ],
    });
    expect(questions[0]).toMatchObject({
      id: "q1",
      prompt: "Which mode should I use?",
      multiSelect: true,
      allowCustom: false,
    });
    expect(questions[0]?.options.map((option) => option.id)).toEqual([
      "agent",
      "plan",
    ]);
  });

  it("honors OpenCode custom/multiple flags", () => {
    const questions = questionsFromUnknown({
      questions: [
        {
          question: "Pick a name",
          multiple: false,
          custom: false,
          options: [{ label: "Alpha" }],
        },
      ],
    });
    expect(questions[0]).toMatchObject({
      prompt: "Pick a name",
      multiSelect: false,
      allowCustom: false,
    });
  });
});

describe("question answers", () => {
  const questions = questionsFromUnknown({
    questions: [
      {
        question: "Which file?",
        options: [{ label: "a.ts" }, { label: "b.ts" }],
      },
    ],
  });
  const question = questions[0]!;

  it("maps selected ids back to labels and custom text", () => {
    expect(
      selectedAnswerLabels(question, {
        kind: "answered",
        answers: { [question.id]: ["b.ts"] },
      }),
    ).toEqual(["b.ts"]);
    expect(
      selectedAnswerLabels(question, {
        kind: "answered",
        answers: { [question.id]: [CUSTOM_OPTION_ID] },
        custom: { [question.id]: "c.ts" },
      }),
    ).toEqual(["c.ts"]);
  });
});
