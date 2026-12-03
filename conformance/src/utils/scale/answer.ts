export interface TimedAnswer {
  status: number;
  ms: number;
  text: string;
  json: () => unknown;
}

export async function timedAnswer(
  call: () => Promise<Response>,
): Promise<TimedAnswer> {
  const start = performance.now();
  let status = 0;
  let text = "";
  try {
    const response = await call();
    const body = await response.text();
    status = response.status;
    text = body;
  } catch (error) {
    text = String(error);
  }
  return {
    status,
    ms: performance.now() - start,
    text,
    json: () => JSON.parse(text) as unknown,
  };
}
