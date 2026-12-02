/**
 * Type-level check: the markdown-script alias has the same types as
 * @mdscript/mds. Each assignment fails to compile if one module has an
 * export that the other does not have, or an export with another type.
 */
import * as alias from 'markdown-script';
import * as mds from '@mdscript/mds';
import type { CompileOptions, CompileResult } from 'markdown-script';
import type { CompileOptions as MdsCompileOptions, CompileResult as MdsCompileResult } from '@mdscript/mds';

export const sameValues: typeof mds = alias;
export const sameValuesBack: typeof alias = mds;

type Equal<A, B> = (<T>() => T extends A ? 1 : 2) extends (<T>() => T extends B ? 1 : 2) ? true : false;
export const sameOptions: Equal<CompileOptions, MdsCompileOptions> = true;
export const sameResult: Equal<CompileResult, MdsCompileResult> = true;
