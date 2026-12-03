export class Tasks {
  private readonly stops: (() => Promise<unknown>)[] = [];

  own<T>(stop: () => Promise<T>): () => Promise<T> {
    let running: Promise<T> | undefined;
    const once = () => (running ??= stop());
    this.stops.push(once);
    return once;
  }

  async stopAll(): Promise<string[]> {
    const outcomes = await Promise.allSettled(this.stops.map((stop) => stop()));
    return outcomes.flatMap((outcome) =>
      outcome.status === "rejected" ? [String(outcome.reason)] : [],
    );
  }
}
