// Reads one question as JSON from each line of the input, answers with one line of JSON.
import readline from "node:readline";

export async function serve(tasks, code) {
  for await (const line of readline.createInterface({ input: process.stdin })) {
    const ask = JSON.parse(line);
    const begin = performance.now();
    let answer;
    try {
      answer = { ok: true, ...(await tasks[ask.do](ask)) };
    } catch (error) {
      answer = {
        ok: false,
        class: error.constructor.name,
        status: error.status ?? null,
        code: code(error) ?? null,
        type: error.type ?? null,
        message: error.message,
        request_id: error.requestID ?? null,
      };
    }
    answer.seconds = (performance.now() - begin) / 1000;
    process.stdout.write(JSON.stringify(answer) + "\n");
  }
}
