export function createLiveState(initial: number) {
    let value = $state(initial);
    return {
        get value() {
            return value;
        },
    };
}
