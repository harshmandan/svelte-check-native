// Checks only the listed files of a project, through the API the
// project's own TypeScript 7.1+ ships (`typescript/async`), and prints
// what `tsc --listFiles --pretty` prints: the diagnostics, then the
// program's files. The program is the whole project; TypeScript's checker
// runs on the listed files alone.
//
// The request is JSON on stdin. Exit code 0: no diagnostics, 1: some.
// Anything else means the check didn't complete, and the caller runs the
// compiler instead.
import { readFileSync, writeSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const INCOMPLETE = 3;

// `process.stdout.write` may still hold text when the process exits.
function print(text) {
    const bytes = Buffer.from(text);
    for (let at = 0; at < bytes.length; ) {
        try {
            at += writeSync(1, bytes, at);
        } catch (error) {
            if (error.code !== 'EAGAIN') throw error;
        }
    }
}

async function check(request) {
    const { API, formatDiagnosticsWithColorAndContext } = await import(
        pathToFileURL(request.api).href
    );
    const api = new API({
        tsserverPath: request.compiler,
        cwd: request.directory,
        runExternalCode: true
    });
    try {
        const snapshot = await api.createSnapshot({ openProjects: [request.config] });
        const program = (
            snapshot.getConfiguredProject(request.config) ?? snapshot.getProjects()[0]
        ).program;
        const names = await program.getSourceFileNames();
        const files = new Set(request.files);
        const directories = request.directories.map((d) => (d.endsWith('/') ? d : d + '/'));
        const listed = names.filter(
            (name) =>
                files.has(name) ||
                directories.some((directory) => name.startsWith(directory))
        );

        // The compiler's order: a problem in the options stops it before
        // it checks types. So does a syntax error, in any file; here only
        // one in a listed file does, or an unrelated file would hide the
        // listed files' errors.
        const found = [...(await program.getConfigFileParsingDiagnostics())];
        let stopped = false;
        const add = (diagnostics) => {
            found.push(...diagnostics);
            stopped ||= diagnostics.length > 0;
        };
        if (listed.length) add(await program.getSyntacticDiagnostics(listed));
        if (!stopped) add(await program.getProgramDiagnostics());
        if (!stopped) {
            if (listed.length) add(await program.getSemanticDiagnostics(listed));
            // Problems of no file, such as a missing global type.
            // TypeScript checks every file to find them, so a run about
            // some files leaves them to the full check.
            if (listed.length === names.length) add(await program.getGlobalDiagnostics());
        }
        print(formatDiagnosticsWithColorAndContext(found, program) + '\n' + names.join('\n') + '\n');
        return found.length ? 1 : 0;
    } finally {
        await api.close();
    }
}

try {
    process.exitCode = await check(JSON.parse(readFileSync(0, 'utf8')));
} catch (error) {
    console.error(error);
    process.exitCode = INCOMPLETE;
}
