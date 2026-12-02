'use strict';
// CommonJS entry of the markdown-script alias. @mdscript/mds is an ES module
// with no "require" export, so require() loads the ESM entry of this package
// (require(esm), Node.js 22.12 and later). That entry imports @mdscript/mds
// with ESM resolution. CommonJS and ESM callers thus share one module instance.
module.exports = require('./index.js');
