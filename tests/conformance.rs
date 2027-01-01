// Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
use sophie_basic::run_source;

fn check(name: &str, source: &str, expected: &str) {
    match run_source(source, Vec::new()) {
        Ok(output) => assert_eq!(output, expected, "case: {name}"),
        Err(error) => panic!("case {name} failed: {error}"),
    }
}

#[test]
fn golden_core_corpus() {
    check(
        "arithmetic",
        "10 PRINT 2+3*4\n20 PRINT (2+3)*4\n30 PRINT 2^8\n",
        "        14\n        20\n       256\n",
    );
    check(
        "strings",
        "10 PRINT \"SOPHIE\";\" BASIC\"\n20 PRINT LEFT$(\"SOPHIE\",3);RIGHT$(\"BASIC\",2)\n",
        "SOPHIE BASIC\nSOPIC\n",
    );
    check(
        "booleans",
        "10 PRINT (1=1);(1<>1);(1<2);NOT 0\n",
        "        -10-1-1\n",
    );
    check(
        "arrays",
        "10 DIM A(2),S$(1)\n20 A(0)=1:A(2)=3:S$(1)=\"x\"\n30 PRINT A(0);A(2);S$(1)\n",
        "         13x\n",
    );
    check(
        "for_step",
        "10 T=0\n20 FOR I=5 TO 1 STEP -2\n30 T=T+I\n40 NEXT I\n50 PRINT T\n",
        "         9\n",
    );
    check(
        "while_repeat",
        "10 W=0\n20 WHILE W<3\n30 W=W+1\n40 ENDWHILE\n50 R=0\n60 REPEAT\n70 R=R+1\n80 UNTIL R=2\n90 PRINT W;R\n",
        "         32\n",
    );
    check(
        "block_if",
        "10 X=2\n20 IF X>1 THEN\n30 PRINT \"big\"\n40 ELSE\n50 PRINT \"small\"\n60 ENDIF\n",
        "big\n",
    );
    check(
        "case",
        "10 X=7\n20 CASE X OF\n30 WHEN 1 TO 4: PRINT \"low\"\n40 WHEN >4: PRINT \"high\"\n50 OTHERWISE: PRINT \"other\"\n60 ENDCASE\n",
        "high\n",
    );
    check(
        "proc_fn",
        "10 PROCSHOW(2)\n20 PRINT FNADD(40,2)\n30 END\n100 DEF PROCSHOW(X)\n110 PRINT X\n120 ENDPROC\n200 DEF FNADD(A,B)\n210 =A+B\n220 ENDPROC\n",
        "         2\n        42\n",
    );
    check(
        "output_param",
        "10 A=1\n20 PROCINC(A)\n30 PRINT A\n40 END\n100 DEF PROCINC(RETURN X)\n110 X=X+1\n120 ENDPROC\n",
        "         2\n",
    );
    check(
        "data",
        "10 DATA \"x\",7\n20 READ A$,N\n30 RESTORE\n40 READ B$\n50 PRINT A$;N;B$\n",
        "x7x\n",
    );
    check(
        "error",
        "10 ON ERROR GOTO 100\n20 ERROR 42,\"bad\"\n30 END\n100 PRINT ERR;ERL;REPORT$\n110 ON ERROR OFF\n",
        "        4220bad\n",
    );
    check(
        "exit",
        "10 T=0\n20 FOR I=1 TO 9\n30 T=T+1\n40 EXIT FOR\n50 NEXT I\n60 PRINT T\n",
        "         1\n",
    );
    check(
        "eval_swap",
        "10 A=1:B=2:SWAP A,B\n20 PRINT A;B;EVAL(\"3*4\")\n",
        "         2112\n",
    );
    check("unnumbered", "PRINT \"a\"\nPRINT \"b\"\n", "a\nb\n");
}
