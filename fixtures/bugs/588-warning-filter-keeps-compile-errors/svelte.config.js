export default {
  compilerOptions: {
    warningFilter: (warning) => !warning.code.startsWith('css_')
  }
};
