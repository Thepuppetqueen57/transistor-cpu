.bits 32
.ram 8K
.raw
; ======================================================================
; TransistorDOS 2.0 - an MS-DOS style operating system
;
;     cargo run --release -- programs/tdos.asm
;
; Commands: HELP DIR TYPE COPY DEL REN ECHO CLS VER MEM CALC COLOR
;           FORMAT ASM TLANG IMPORT EXPORT REM EXIT, and batch files (NAME
;           or NAME.BAT).
;           ASM file assembles and runs an assembly program from the disk.
;           TLANG file.t --RUN transpiles a T program and runs it;
;           TLANG file.t out.asm transpiles it into an assembly file.
;           IMPORT name host-file copies a file from the host computer onto
;           the disk; EXPORT name host-file copies a disk file out to it.
;           AUTOEXEC.BAT runs at boot.
;
; DISK LAYOUT (byte addresses; the disk keeps its contents between runs)
;   0          magic "TDOS"
;   4          first free byte of the file area
;   16         directory: 20-byte entries of name0 name1 name2 start length
;              (name0 = 0: empty). One entry per 256 bytes of disk, 16 to 128.
;   dirend     file area: files are contiguous and start on a multiple of 4;
;              deleting one closes the gap
;
; CONVENTIONS
;   a5 = read position in the command line. Commands jump back to `main`,
;   which resets sp, so errors can bail out from any depth.
; ======================================================================
.equ MAGIC0, 0x4454             ; "TD"
.equ MAGIC1, 0x534F             ; "OS"
.equ D_FREE, 4
.equ D_DIR, 16
.equ ESIZE, 20
.equ E_START, 12
.equ E_LEN, 16
.equ LINEMAX, 127
.equ CTRL_Z, 26
.equ ESC, 27
.equ HOST_SIZE, 0               ; host operations (see `host` in the README)
.equ HOST_IMPORT, 1
.equ HOST_EXPORT, 2
.equ HOST_TRANSPILE, 3          ; turns a T program into assembly (TLANG)
.equ IBUF_MAX, 128        ; most numbers ASM passes to a program

boot:
    mov  a0, #stacktop          ; remember where RAM ends
    str  sp, [a0]
    dsize a4                    ; disk size in bytes
    lsr  a1, a4, #8             ; directory entries: size / 256 ...
    cmp  a1, #16
    bhs  boot_min
    mov  a1, #16
boot_min:
    cmp  a1, #128               ; ... from 16 to 128
    bls  boot_max
    mov  a1, #128
boot_max:
    lsl  a2, a1, #4
    lsl  a1, a1, #2
    add  a1, a1, a2             ; entries * 20
    add  a1, a1, #D_DIR
    mov  a0, #dirend
    str  a1, [a0]
    mov  a0, #0
    dldr a1, [a0]
    ldr  r0, =0x534F4454        ; "TDOS"
    mov  r1, a1
    cmp  r0, r1
    beq  boot_ready
    bl   wipe                   ; a new disk: format it and add the
    bl   install                ; starter files
boot_ready:
    mov  a0, #s_autoexec        ; run AUTOEXEC.BAT if there is one
    mov  a5, a0
    mov  a0, #name1
    mov  a1, #0
    ldr  r0, [a5]
    str  r0, [a0]
    ldr  r0, [a5, #1]
    str  r0, [a0, #1]
    ldr  r0, [a5, #2]
    str  r0, [a0, #2]
    bl   find
    mov  a0, #batch
    str  a1, [a0]
    str  r7, [a0, #1]           ; r7 is still 0

; ---------------------------------------------------------------- shell
main:
    mov  a0, #stacktop
    ldr  sp, [a0]
    mov  a0, #batch
    ldr  a1, [a0]
    cbnz a1, batch_line
    mov  a0, #s_prompt
    bl   puts
    bl   readline

execute:
    mov  a5, #line
    bl   skip_spaces
    cbz  a2, main               ; empty line
    cmp  a2, #'@'
    bne  exec_word
    add  a5, a5, #1
exec_word:
    mov  a0, #name1
    bl   token
    cbz  a1, main
    ; --- look the word up in the command table ---
    mov  a3, #commands
    mov  a0, #name1
    ldr  r2, [a0, #2]           ; commands are at most 8 letters
    cbnz r2, run_batch
    ldr  r0, [a0]
    ldr  r1, [a0, #1]
find_cmd:
    ldr  r2, [a3]
    cbz  r2, run_batch          ; end of table
    cmp  r2, r0
    bne  next_cmd
    ldr  r2, [a3, #1]
    cmp  r2, r1
    bne  next_cmd
    ldr  a3, [a3, #2]
    bx   a3
next_cmd:
    add  a3, a3, #3
    b    find_cmd

; ---------------------------------------------------------------- batch
; Not a command: is it NAME.BAT, or NAME with a .BAT file?
; a1 = length of the word, a5 = the character after it
run_batch:
    mov  a4, #0                 ; does the word contain a dot?
    mov  a3, a5
    sub  a2, a5, a1
dot_scan:
    cmp  a2, a3
    bhs  dot_done
    ldr  a0, [a2]
    add  a2, a2, #1
    cmp  a0, #'.'
    bne  dot_scan
    mov  a4, #1
    b    dot_scan
dot_done:
    mov  a0, #name1
    cbnz a4, have_ext
    mov  a2, #'.'               ; append ".BAT"
    bl   pack
    mov  a2, #'B'
    bl   pack
    mov  a2, #'A'
    bl   pack
    mov  a2, #'T'
    bl   pack
    b    start_batch
have_ext:                       ; only .BAT files can be run
    sub  a3, a5, #4
    ldr  a2, [a3]
    cmp  a2, #'.'
    bne  bad_command
    ldr  a2, [a3, #1]
    bic  a2, a2, #32            ; upper case
    cmp  a2, #'B'
    bne  bad_command
    ldr  a2, [a3, #2]
    bic  a2, a2, #32
    cmp  a2, #'A'
    bne  bad_command
    ldr  a2, [a3, #3]
    bic  a2, a2, #32
    cmp  a2, #'T'
    bne  bad_command
start_batch:
    mov  a0, #name1
    bl   find
    cbz  a1, bad_command
    mov  a0, #batch
    str  a1, [a0]
    mov  a1, #0
    str  a1, [a0, #1]           ; position in the file
    b    main

; fetch the next line of the running batch file (a1 = its entry)
batch_line:
    dldr r0, [a1]
    cbz  r0, batch_end          ; the file was deleted
    dldr a3, [a1, #E_LEN]
    ldr  a4, [a0, #1]           ; position
    cmp  a4, a3
    bhs  batch_end
    mov  a5, #line
batch_char:
    cmp  a4, a3
    bhs  batch_got
    bl   getbyte                ; a2 = byte a4 of file a1
    add  a4, a4, #1
    cmp  a2, #'\n'
    beq  batch_got
    cmp  a5, #line+LINEMAX
    bhs  batch_char
    str  a2, [a5]
    add  a5, a5, #1
    b    batch_char
batch_got:
    mov  a2, #0
    str  a2, [a5]
    mov  a0, #batch
    str  a4, [a0, #1]
    mov  a0, #line
    ldr  a2, [a0]
    cmp  a2, #'@'               ; @ = do not show the line
    beq  execute
    mov  a0, #s_prompt
    bl   puts
    mov  a0, #line
show_line:
    ldr  a2, [a0]
    cbz  a2, show_done
    putc a2
    add  a0, a0, #1
    b    show_line
show_done:
    putc #'\n'
    b    execute
batch_end:
    mov  a1, #0
    str  a1, [a0]
    b    main

; ---------------------------------------------------------------- errors
bad_command:
    mov  a0, #s_bad
    b    fail
no_file:
    mov  a0, #s_nofile
    b    fail
disk_full:
    mov  a0, #s_full
    b    fail
syntax:
    mov  a0, #s_syntax
    b    fail
duplicate:
    mov  a0, #s_dup
    b    fail
overflow:
    mov  a0, #s_over
fail:                           ; print a message and go back to the prompt
    bl   puts
    b    main

; ---------------------------------------------------------------- simple commands
cmd_help:
    mov  a0, #s_help
    bl   puts_text
    b    main
cmd_ver:
    mov  a0, #s_ver
    b    fail
cmd_cls:
    mov  a0, #s_cls
    b    fail
cmd_exit:
    hlt

cmd_echo:
    ldr  a2, [a5]
    cbz  a2, echo_end
    add  a5, a5, #1             ; drop the space after ECHO
echo_loop:
    ldr  a2, [a5]
    cbz  a2, echo_end
    putc a2
    add  a5, a5, #1
    b    echo_loop
echo_end:
    putc #'\n'
    b    main

cmd_color:                      ; COLOR 0-7, or COLOR to reset
    bl   skip_spaces
    putc #ESC
    putc #'['
    cbz  a2, color_reset
    putc #'3'
    putc a2
    b    color_end
color_reset:
    putc #'0'
color_end:
    putc #'m'
    b    main

cmd_mem:
    mov  a0, #s_ram
    bl   puts
    msize a0
    lsr  a0, a0, #10
    mov  r0, a0
    bl   decimal
    mov  a0, #s_kb
    bl   puts
    mov  a0, #s_disk
    bl   puts
    bl   print_free
    b    main

; ---------------------------------------------------------------- DIR
cmd_dir:
    mov  a0, #s_dirhead
    bl   puts
    mov  a4, #D_DIR
    mov  r4, #0                 ; files shown
dir_loop:
    dldr r0, [a4]
    cbz  r0, dir_next
    add  r4, r4, #1
    mov  a0, #name1             ; bring the name into RAM to print it
    str  r0, [a0]
    dldr r0, [a4, #4]
    str  r0, [a0, #1]
    dldr r0, [a4, #8]
    str  r0, [a0, #2]
    mov  a3, #12
    bl   putsn                  ; a3 = characters not used
    add  a3, a3, #2
dir_pad:
    putc #' '
    sub  a3, a3, #1
    cbnz a3, dir_pad
    dldr r0, [a4, #E_LEN]
    bl   decimal
    putc #'\n'
dir_next:
    add  a4, a4, #ESIZE
    mov  a0, #dirend
    ldr  a0, [a0]
    cmp  a4, a0
    blo  dir_loop
    mov  r0, r4
    bl   decimal
    mov  a0, #s_files
    bl   puts
    bl   print_free
    b    main

; ---------------------------------------------------------------- TYPE
cmd_type:
    bl   existing               ; a1 = entry
    dldr a3, [a1, #E_LEN]
    mov  a4, #0
    mov  a2, #'\n'
type_loop:
    cmp  a4, a3
    bhs  type_end
    bl   getbyte
    putc a2
    add  a4, a4, #1
    b    type_loop
type_end:
    cmp  a2, #'\n'              ; finish on a fresh line
    beq  main
    putc #'\n'
    b    main

; ---------------------------------------------------------------- DEL, REN
cmd_del:
    bl   existing
    bl   delete
    b    main

cmd_ren:
    bl   existing
    mov  a4, a1
    bl   second_name            ; name2
    bl   find
    cbnz a1, duplicate
    ldr  r0, [a0]
    dstr r0, [a4]
    ldr  r0, [a0, #1]
    dstr r0, [a4, #4]
    ldr  r0, [a0, #2]
    dstr r0, [a4, #8]
    b    main

; ---------------------------------------------------------------- COPY
cmd_copy:
    bl   first_name             ; name1
    ldr  r0, [a0]
    ldr  r1, =0x4E4F43          ; "CON"
    cmp  r0, r1
    beq  copy_con
    bl   find
    cbz  a1, no_file
    mov  a4, a1                 ; source entry
    bl   second_name
    bl   find
    cbz  a1, copy_new
    cmp  a1, a4
    beq  duplicate              ; onto itself
    bl   delete                 ; replace the old target
copy_new:
    bl   free_entry             ; fail early if the directory is full
    dldr a3, [a4, #E_LEN]
    add  a0, a3, #3
    bic  a0, a0, #3             ; bytes to copy, in whole words
    mov  a1, #D_FREE
    dldr a1, [a1]               ; destination
    add  a2, a1, a0
    dsize r0
    mov  r1, a2
    cmp  r1, r0
    bhi  disk_full
    dldr a2, [a4, #E_START]
copy_words:
    cbz  a0, copy_done
    dldr r1, [a2]
    dstr r1, [a1]
    add  a1, a1, #4
    add  a2, a2, #4
    sub  a0, a0, #4
    b    copy_words
copy_done:
    mov  a0, #wlen
    str  a3, [a0]
    b    copy_commit

copy_con:                       ; type a file in; end with Ctrl-Z
    bl   second_name
    bl   find
    cbz  a1, con_new
    bl   delete
con_new:
    bl   free_entry
    mov  a0, #wlen
    mov  r0, #0
    str  r0, [a0]
con_line:
    bl   readline
    mov  a4, #line
    ldr  a2, [a4]
    cmp  a2, #'.'               ; a lone "." also ends the file
    bne  con_char
    ldr  a2, [a4, #1]
    cbz  a2, copy_commit
con_char:
    ldr  a2, [a4]
    cmp  a2, #CTRL_Z
    beq  copy_commit
    cbz  a2, con_eol
    bl   append
    add  a4, a4, #1
    b    con_char
con_eol:
    mov  a2, #'\n'
    bl   append
    b    con_line

copy_commit:                    ; make the directory entry for name2
    bl   free_entry             ; a1 = empty entry
    mov  a2, #D_FREE
    dldr a3, [a2]
    dstr a3, [a1, #E_START]
    mov  a0, #wlen
    ldr  a4, [a0]
    dstr a4, [a1, #E_LEN]
    add  a4, a4, #3
    bic  a4, a4, #3
    add  a3, a3, a4
    dstr a3, [a2]
    mov  a0, #name2             ; the name goes in last
    ldr  r0, [a0, #1]
    dstr r0, [a1, #4]
    ldr  r0, [a0, #2]
    dstr r0, [a1, #8]
    ldr  r0, [a0]
    dstr r0, [a1]
    mov  a0, #s_copied
    b    fail

; ---------------------------------------------------------------- IMPORT, EXPORT
; IMPORT name host-file: copy a file from the host computer onto the disk.
; EXPORT name host-file: copy a disk file out to the host computer.
; The host file name is the rest of the line. The copying is done by the
; `host` instruction, which reads the name from `line`.
cmd_import:
    bl   second_name            ; name2: the name the file gets on the disk
    bl   skip_spaces
    cbz  a2, syntax             ; no host file name
    mov  a0, #hblock
    mov  r0, #HOST_SIZE
    str  r0, [a0]
    str  a5, [a0, #3]
    host r0, a0                 ; how big is the host file?
    cbnz r0, main
    mov  a0, #hblock
    ldr  a4, [a0, #2]           ; a4 = its size in bytes
    mov  a0, #name2
    bl   find                   ; a file of that name is replaced
    cbz  a1, imp_room
    bl   delete
imp_room:
    bl   free_entry             ; fail early if the directory is full
    mov  a1, #D_FREE
    dldr a1, [a1]               ; the file goes at the end of the file area
    add  a2, a4, #3
    bic  a2, a2, #3
    add  a2, a1, a2
    dsize r0
    cmp  a2, r0
    bhi  disk_full
    mov  a0, #hblock
    mov  r0, #HOST_IMPORT
    str  r0, [a0]
    str  a1, [a0, #1]
    str  a4, [a0, #2]
    host r0, a0                 ; copy the host file onto the disk
    cbnz r0, main
    mov  a0, #wlen
    str  a4, [a0]
    b    copy_commit            ; make the directory entry, as COPY does

cmd_export:
    bl   existing               ; a1 = the disk file
    bl   skip_spaces
    cbz  a2, syntax             ; no host file name
    mov  a0, #hblock
    mov  r0, #HOST_EXPORT
    str  r0, [a0]
    dldr a2, [a1, #E_START]
    str  a2, [a0, #1]
    dldr a2, [a1, #E_LEN]
    str  a2, [a0, #2]
    str  a5, [a0, #3]
    host r0, a0                 ; copy the file out to the host
    cbnz r0, main
    mov  a0, #s_copied
    b    fail

; ---------------------------------------------------------------- FORMAT
cmd_format:
    mov  a0, #s_sure
    bl   puts
    bl   readline
    mov  a0, #line
    ldr  a2, [a0]
    bic  a2, a2, #32
    cmp  a2, #'Y'
    bne  main
    bl   wipe
    b    main

; write an empty file system
wipe:
    mov  a1, #D_DIR
    mov  a2, #dirend
    ldr  a2, [a2]
    mov  r0, #0
wipe_loop:
    dstr r0, [a1]
    add  a1, a1, #ESIZE
    cmp  a1, a2
    blo  wipe_loop
    mov  a1, #D_FREE
    dstr a2, [a1]
    ldr  r0, =0x534F4454        ; "TDOS"
    mov  a1, #0
    dstr r0, [a1]
    ret

; copy the starter files from RAM to a freshly wiped disk.
; `starters`: name (3 words), length, address of the packed text; 0 ends
install:
    mov  a4, #starters
    mov  a1, #D_DIR             ; next directory entry
inst_file:
    ldr  r0, [a4]
    cbz  r0, inst_done
    dstr r0, [a1]
    ldr  r0, [a4, #1]
    dstr r0, [a1, #4]
    ldr  r0, [a4, #2]
    dstr r0, [a1, #8]
    mov  a2, #D_FREE
    dldr a3, [a2]               ; where the data goes
    dstr a3, [a1, #E_START]
    ldr  a0, [a4, #3]
    dstr a0, [a1, #E_LEN]
    add  a0, a0, #3
    lsr  a0, a0, #2             ; words
    ldr  a5, [a4, #4]
inst_word:
    cbz  a0, inst_next
    ldr  r0, [a5]
    dstr r0, [a3]
    add  a5, a5, #1
    add  a3, a3, #4
    sub  a0, a0, #1
    b    inst_word
inst_next:
    dstr a3, [a2]
    add  a1, a1, #ESIZE
    add  a4, a4, #5
    b    inst_file
inst_done:
    ret

; ---------------------------------------------------------------- ASM
; ASM file (".ASM" may be left off): assemble it and run it
cmd_asm:
    bl   skip_spaces
    mov  a4, a5                 ; start of the word
    bl   first_name             ; name1; a1 = length
asm_dot:
    cmp  a4, a5
    bhs  asm_add_ext
    ldr  a2, [a4]
    add  a4, a4, #1
    cmp  a2, #'.'
    beq  asm_find
    b    asm_dot
asm_add_ext:
    mov  a2, #'.'
    bl   pack
    mov  a2, #'A'
    bl   pack
    mov  a2, #'S'
    bl   pack
    mov  a2, #'M'
    bl   pack
asm_find:                       ; numbers after the name are the program's inputs
    mov  a0, #ibuf
    mov  r0, #0
    str  r0, [a0]               ; count
asm_args:
    bl   skip_spaces
    cbz  a2, asm_args_done
    bl   number                 ; r0 = the next number
    mov  a0, #ibuf
    ldr  a2, [a0]
    cmp  a2, #IBUF_MAX
    bhs  overflow
    add  a3, a0, a2
    add  a3, a3, #1
    str  r0, [a3]
    add  a2, a2, #1
    str  a2, [a0]
    b    asm_args
asm_args_done:
    mov  a0, #ibuf
    inputs a0                   ; they become the `in` ports of the program
    mov  a0, #name1
    bl   find
    cbz  a1, no_file
    dldr a2, [a1, #E_START]
    dldr a3, [a1, #E_LEN]
    exec r0, a2, a3             ; the machine comes back here afterwards
    b    main

; ---------------------------------------------------------------- TLANG
; TLANG file.t --RUN [numbers]: transpile the T program, then run it at once.
;     Nothing is saved: the assembly sits in the free space at the end of the
;     disk, and `exec` runs it from there.
; TLANG file.t out.asm: transpile it and save the assembly as out.asm.
; The transpiling is done by the `host` instruction, which also reads the
; imports. Its output goes into the free space first, so a file is only made
; when the program compiled. The numbers go to the program's `in` ports.
cmd_tlang:
    bl   skip_spaces
    mov  a4, a5
    bl   first_name             ; name1: the T file, .T added if it has no ext
    mov  a0, #name1
    mov  a3, #s_ext_t
    bl   add_ext
    bl   skip_spaces
    mov  a4, a5
    cbz  a2, syntax             ; needs --RUN or an output name
    bl   second_name            ; name2: --RUN, or the output file
    mov  a0, #name2
    ldr  r0, [a0]
    ldr  r1, =0x55522D2D        ; "--RU"
    cmp  r0, r1
    bne  tl_save
    ldr  r0, [a0, #1]
    cmp  r0, #'N'
    bne  tl_save

tl_run:
    mov  a0, #ibuf              ; the numbers after --RUN, as ASM takes them
    mov  r0, #0
    str  r0, [a0]
tl_args:
    bl   skip_spaces
    cbz  a2, tl_args_done
    bl   number
    mov  a0, #ibuf
    ldr  a2, [a0]
    cmp  a2, #IBUF_MAX
    bhs  overflow
    add  a3, a0, a2
    add  a3, a3, #1
    str  r0, [a3]
    add  a2, a2, #1
    str  a2, [a0]
    b    tl_args
tl_args_done:
    bl   tl_build
    mov  a0, #ibuf
    inputs a0
    mov  a0, #D_FREE
    dldr a2, [a0]               ; the assembly starts at the end of the files
    mov  a0, #wlen
    ldr  a3, [a0]
    exec r0, a2, a3             ; the machine comes back here afterwards
    b    main

tl_save:
    mov  a0, #name2             ; .ASM added if the output name has no ext
    mov  a3, #s_ext_asm
    bl   add_ext
    bl   skip_spaces
    cbnz a2, syntax             ; nothing may follow the output name
    bl   tl_build               ; compile first: a wrong program changes nothing
    mov  a0, #name2
    bl   find
    cbz  a1, tl_commit          ; a new name
    mov  a4, a1
    mov  a0, #name1
    bl   find
    cmp  a1, a4
    beq  duplicate              ; the output would be the program itself
    mov  a1, a4
    bl   delete                 ; an old file of that name is replaced
    bl   tl_build               ; the disk has changed: compile again
tl_commit:
    bl   copy_commit            ; make the entry, as COPY does

; Transpile the T file name1 into the free space at the end of the disk. Its
; length is left in wlen. A wrong program prints its message and goes to main.
tl_build:
    push {lr}
    mov  a2, #0                 ; the name, one character per word, for messages
tl_name:
    cmp  a2, #12
    bhs  tl_name_done
    lsr  a1, a2, #2
    mov  a3, #name1
    add  a3, a3, a1
    ldr  r0, [a3]
    and  r1, a2, #3
    lsl  r1, r1, #3
    lsr  r0, r0, r1
    and  r0, r0, #255
    mov  a3, #tname
    add  a3, a3, a2
    str  r0, [a3]
    add  a2, a2, #1
    b    tl_name
tl_name_done:
    mov  a0, #name1
    bl   find
    cbz  a1, no_file
    dldr a3, [a1, #E_START]     ; the T program on the disk
    dldr a4, [a1, #E_LEN]
    mov  a0, #hblock
    mov  r0, #HOST_TRANSPILE
    str  r0, [a0]
    str  a3, [a0, #1]
    str  a4, [a0, #2]
    mov  r0, #tname
    str  r0, [a0, #3]
    mov  a2, #D_FREE
    dldr r0, [a2]
    str  r0, [a0, #4]           ; the assembly goes at the end of the files
    host r0, a0
    cbnz r0, main
    mov  a0, #hblock
    ldr  r0, [a0, #2]           ; how long the assembly is
    mov  a0, #wlen
    str  r0, [a0]
    pop  {pc}

; Add the extension at [a3] (one character per word, 0 ends it) to the name at
; a0, whose length is a1 -- unless the word from a4 to a5 has a dot already.
; Uses a2, a3, a4, r0-r2.
add_ext:
    push {lr}
    push {a3}
    mov  a2, a4
ext_scan:
    cmp  a2, a5
    bhs  ext_add
    ldr  r0, [a2]
    add  a2, a2, #1
    cmp  r0, #'.'
    bne  ext_scan
    pop  {a3}                   ; it has one: nothing to add
    pop  {pc}
ext_add:
    pop  {a4}                   ; a4 = the extension
ext_loop:
    ldr  a2, [a4]
    cbz  a2, ext_done
    bl   pack
    add  a4, a4, #1
    b    ext_loop
ext_done:
    pop  {pc}

; ---------------------------------------------------------------- CALC
; CALC a+b, a-b, a*b (or axb), a/b   on 32-bit whole numbers
cmd_calc:
    bl   number
    mov  r4, r0
    bl   skip_spaces
    mov  a4, a2                 ; operator
    add  a5, a5, #1
    bl   number
    mov  r5, r0
    bl   skip_spaces
    cbnz a2, syntax
    cmp  a4, #'+'
    beq  calc_add
    cmp  a4, #'-'
    beq  calc_sub
    cmp  a4, #'*'
    beq  calc_mul
    cmp  a4, #'x'
    beq  calc_mul
    cmp  a4, #'/'
    beq  calc_div
    b    syntax
calc_add:
    adds r0, r4, r5
    bhs  overflow
    b    calc_show
calc_sub:
    subs r0, r4, r5
    bhs  calc_show
    putc #'-'
    sub  r0, r5, r4
    b    calc_show
calc_mul:
    mov  r0, #0
mul_loop:
    cbz  r5, calc_show
    tst  r5, #1
    beq  mul_skip
    adds r0, r0, r4
    bhs  overflow
mul_skip:
    lsr  r5, r5, #1
    cbz  r5, calc_show
    adds r4, r4, r4
    bhs  overflow
    b    mul_loop
calc_div:
    cbz  r5, div_zero
    mov  r6, #0                 ; remainder
    mov  a4, #32
div_loop:
    adds r4, r4, r4             ; (remainder : quotient) <<= 1
    adcs r6, r6, r6
    bhs  div_fits
    cmp  r6, r5
    blo  div_next
div_fits:
    sub  r6, r6, r5
    orr  r4, r4, #1
div_next:
    sub  a4, a4, #1
    cbnz a4, div_loop
    mov  r0, r4
    bl   decimal
    cbz  r6, calc_end
    mov  a0, #s_rem
    bl   puts
    mov  r0, r6
    b    calc_show
calc_show:
    bl   decimal
calc_end:
    putc #'\n'
    b    main
div_zero:
    mov  a0, #s_div0
    b    fail

; read a decimal number at a5 into r0
number:
    push {lr}
    bl   skip_spaces
    mov  r0, #0
    mov  a3, #0                 ; digits seen
    ldr  r3, =429496729
num_loop:
    ldr  a2, [a5]
    sub  a2, a2, #'0'
    cmp  a2, #9
    bhi  num_end
    cmp  r0, r3
    bhi  overflow
    lsl  r1, r0, #3
    lsl  r0, r0, #1
    add  r0, r0, r1             ; r0 * 10
    mov  r1, a2
    adds r0, r0, r1
    bhs  overflow
    add  a5, a5, #1
    add  a3, a3, #1
    b    num_loop
num_end:
    cbz  a3, syntax
    pop  {pc}

; ---------------------------------------------------------------- file system
; read the next word of the command into name1 / name2; a0 = that buffer
first_name:
    mov  a0, #name1
    b    need_name
second_name:
    mov  a0, #name2
need_name:
    push {lr}
    bl   skip_spaces
    bl   token
    cbz  a1, syntax
    pop  {pc}

; read a file name that must exist; a1 = its entry
existing:
    push {lr}
    bl   first_name
    bl   find
    cbz  a1, no_file
    pop  {pc}

; find the file named at [a0]; a1 = its directory entry, or 0.
; Uses a2, r0, r1.
find:
    mov  a1, #D_DIR
    mov  a2, #dirend
    ldr  a2, [a2]
find_loop:
    dldr r0, [a1]
    ldr  r1, [a0]
    cmp  r0, r1
    bne  find_next
    dldr r0, [a1, #4]
    ldr  r1, [a0, #1]
    cmp  r0, r1
    bne  find_next
    dldr r0, [a1, #8]
    ldr  r1, [a0, #2]
    cmp  r0, r1
    bne  find_next
    ret
find_next:
    add  a1, a1, #ESIZE
    cmp  a1, a2
    blo  find_loop
    mov  a1, #0
    ret

; a1 = an empty directory entry, or "disk full".  Uses a2, r0.
free_entry:
    mov  a1, #D_DIR
    mov  a2, #dirend
    ldr  a2, [a2]
free_loop:
    dldr r0, [a1]
    cbz  r0, free_found
    add  a1, a1, #ESIZE
    cmp  a1, a2
    blo  free_loop
    b    disk_full
free_found:
    ret

; delete the file whose entry is a1, then close the gap in the file area.
; Uses a0-a3, r0.  a4 is preserved.
delete:
    push {a4}
    mov  r0, #0
    dstr r0, [a1]
    dldr a2, [a1, #E_START]     ; a2 = start of the hole
    dldr a4, [a1, #E_LEN]
    add  a4, a4, #3
    bic  a4, a4, #3             ; a4 = size of the hole
    mov  a0, #D_FREE
    dldr a3, [a0]
    sub  a1, a3, a4
    dstr a1, [a0]
    mov  a0, a2                 ; destination
    add  a1, a2, a4             ; source
del_move:
    cmp  a1, a3
    bhs  del_fix
    dldr r0, [a1]
    dstr r0, [a0]
    add  a0, a0, #4
    add  a1, a1, #4
    b    del_move
del_fix:                        ; files above the hole moved down
    mov  a1, #D_DIR
    mov  a3, #dirend
    ldr  a3, [a3]
del_entry:
    dldr a0, [a1, #E_START]
    cmp  a0, a2
    bls  del_skip
    sub  a0, a0, a4
    dstr a0, [a1, #E_START]
del_skip:
    add  a1, a1, #ESIZE
    cmp  a1, a3
    blo  del_entry
    pop  {a4}
    ret

; a2 = byte number a4 of the file with entry a1.  Uses a0.
getbyte:
    dldr a0, [a1, #E_START]
    add  a0, a0, a4
    dldrb a2, [a0]
    ret

; add the byte a2 to the file being written.  Uses a0, a1, a3.
append:
    mov  a0, #D_FREE
    dldr a3, [a0]
    mov  a0, #wlen
    ldr  a1, [a0]
    add  a3, a3, a1
    dsize a0
    cmp  a3, a0
    bhs  disk_full
    dstrb a2, [a3]
    add  a1, a1, #1
    mov  a0, #wlen
    str  a1, [a0]
    ret

; ---------------------------------------------------------------- text input
; read a line into `line` (zero terminated). Halts at end of input.
readline:
    mov  a0, #line
rl_key:
    getc a1
    blo  cmd_exit
    cmp  a1, #'\n'
    beq  rl_done
    cmp  a1, #8
    beq  rl_back
    cmp  a1, #127
    beq  rl_back
    cmp  a1, #CTRL_Z
    beq  rl_ctrlz
    cmp  a1, #ESC
    beq  rl_escape
    cmp  a1, #9                 ; a tab is stored as a space
    bne  rl_printable
    mov  a1, #' '
rl_printable:
    cmp  a1, #32
    blo  rl_key                 ; ignore other control keys
    cmp  a0, #line+LINEMAX
    bhs  rl_key
    putc a1
rl_store:
    str  a1, [a0]
    add  a0, a0, #1
    b    rl_key
rl_ctrlz:
    cmp  a0, #line+LINEMAX
    bhs  rl_key
    putc #'^'
    putc #'Z'
    b    rl_store
rl_back:
    cmp  a0, #line
    bls  rl_key
    sub  a0, a0, #1
    putc #8
    putc #' '
    putc #8
    b    rl_key
rl_escape:                      ; Esc abandons the line, as in DOS
    pollc a1                    ; swallow the rest of arrow-key codes
    bhs  rl_escape
    putc #'\\'
    putc #'\n'
    b    readline
rl_done:
    mov  a1, #0
    str  a1, [a0]
    putc #'\n'
    ret

; ---------------------------------------------------------------- parsing
; move a5 past spaces; a2 = the character there
skip_spaces:
    ldr  a2, [a5]
    cmp  a2, #' '
    bne  skip_done
    add  a5, a5, #1
    b    skip_spaces
skip_done:
    ret

; copy the word at a5, upper-cased, into the 3-word name at [a0]
; a1 = its length (at most 12; the rest is dropped)
token:
    push {lr}
    mov  r0, #0
    str  r0, [a0]
    str  r0, [a0, #1]
    str  r0, [a0, #2]
    mov  a1, #0
tok_loop:
    ldr  a2, [a5]
    cbz  a2, tok_done
    cmp  a2, #' '
    beq  tok_done
    cmp  a2, #'a'
    blo  tok_put
    cmp  a2, #'z'
    bhi  tok_put
    sub  a2, a2, #32
tok_put:
    bl   pack
    add  a5, a5, #1
    b    tok_loop
tok_done:
    pop  {pc}

; add character a2 to the name at [a0], length a1.  Uses a3, r0-r2.
pack:
    cmp  a1, #12
    bhs  pack_full
    lsr  a3, a1, #2
    add  a3, a0, a3
    and  r2, a1, #3
    lsl  r2, r2, #3
    mov  r1, a2
    lsl  r1, r1, r2
    ldr  r0, [a3]
    orr  r0, r0, r1
    str  r0, [a3]
    add  a1, a1, #1
pack_full:
    ret

; ---------------------------------------------------------------- text output
; print the packed string at [a0]
puts:
    mov  a3, #0xffff
; print at most a3 characters; a3 = how many were not used
putsn:
    ldr  r0, [a0]
    mov  a2, #4
puts_byte:
    cbz  a3, puts_done
    and  a1, r0, #255
    cbz  a1, puts_done
    putc a1
    sub  a3, a3, #1
    lsr  r0, r0, #8
    sub  a2, a2, #1
    cbnz a2, puts_byte
    add  a0, a0, #1
    b    putsn
puts_done:
    ret

; print the text at [a0], one character per word, up to a 0
puts_text:
    ldr  a1, [a0]
    cbz  a1, puts_text_done
    putc a1
    add  a0, a0, #1
    b    puts_text
puts_text_done:
    ret

; print "<n> bytes free"
print_free:
    push {lr}
    mov  a0, #D_FREE
    dldr a1, [a0]
    dsize a0
    sub  a0, a0, a1
    mov  r0, a0
    bl   decimal
    mov  a0, #s_free
    bl   puts
    pop  {pc}

; print r0 in decimal.  Uses a0-a2, r0-r2.
decimal:
    mov  a0, #powers
    mov  a1, #0                 ; set once a digit has been printed
dec_power:
    ldr  r1, [a0]
    cbz  r1, dec_end
    mov  a2, #'0'
dec_sub:
    cmp  r0, r1
    blo  dec_digit
    sub  r0, r0, r1
    add  a2, a2, #1
    b    dec_sub
dec_digit:
    cmp  a2, #'0'
    bne  dec_print
    cbnz a1, dec_print
    cmp  r1, #1
    bne  dec_skip
dec_print:
    putc a2
    mov  a1, #1
dec_skip:
    add  a0, a0, #1
    b    dec_power
dec_end:
    ret

; ======================================================================
.data
; --- messages (the text is shown beside the packed words) ---
s_prompt:   ; "A:\\>"
    .word 0x3E5C3A41, 0x00000000
s_ver:      ; "TransistorDOS 2.0\n"
    .word 0x6E617254, 0x74736973, 0x4F44726F, 0x2E322053, 0x00000A30
s_help:     ; the help text (one character per word)
    .asciz "DIR  TYPE f  DEL f  REN a b  COPY a b\nCOPY CON f (end: Ctrl-Z)  ASM f\nTLANG f.t --RUN  TLANG f.t out.asm\nIMPORT name hostfile  EXPORT name hostfile\nECHO  CLS  VER  MEM  COLOR 0-7  FORMAT\nCALC 6*7  REM  EXIT  batchfile\n"
s_cls:      ; "\x1b[2J\x1b[H"
    .word 0x4A325B1B, 0x00485B1B
s_bad:      ; "Bad command or file name\n"
    .word 0x20646142, 0x6D6D6F63, 0x20646E61, 0x6620726F, 0x20656C69, 0x656D616E
    .word 0x0000000A
s_nofile:   ; "File not found\n"
    .word 0x656C6946, 0x746F6E20, 0x756F6620, 0x000A646E
s_full:     ; "Insufficient disk space\n"
    .word 0x75736E49, 0x63696666, 0x746E6569, 0x73696420, 0x7073206B, 0x0A656361
    .word 0x00000000
s_syntax:   ; "Syntax error\n"
    .word 0x746E7953, 0x65207861, 0x726F7272, 0x0000000A
s_dup:      ; "Duplicate file name\n"
    .word 0x6C707544, 0x74616369, 0x69662065, 0x6E20656C, 0x0A656D61, 0x00000000
s_over:     ; "Overflow\n"
    .word 0x7265764F, 0x776F6C66, 0x0000000A
s_div0:     ; "Divide by zero\n"
    .word 0x69766944, 0x62206564, 0x657A2079, 0x000A6F72
s_copied:   ; "1 file(s) copied\n"
    .word 0x69662031, 0x7328656C, 0x6F632029, 0x64656970, 0x0000000A
s_sure:     ; "Erase all files (Y/N)? "
    .word 0x73617245, 0x6C612065, 0x6966206C, 0x2073656C, 0x4E2F5928, 0x00203F29
s_dirhead:  ; " Directory of A:\\\n\n"
    .word 0x72694420, 0x6F746365, 0x6F207972, 0x3A412066, 0x000A0A5C
s_files:    ; " file(s)  "
    .word 0x6C696620, 0x29732865, 0x00002020
s_free:     ; " bytes free\n"
    .word 0x74796220, 0x66207365, 0x0A656572, 0x00000000
s_ram:      ; "RAM: "
    .word 0x3A4D4152, 0x00000020
s_kb:       ; " KB\n"
    .word 0x0A424B20, 0x00000000
s_disk:     ; "Disk: "
    .word 0x6B736944, 0x0000203A
s_rem:      ; " r "
    .word 0x00207220
s_ext_t:    ; ".T", one character per word (as add_ext reads it)
    .word '.', 'T', 0
s_ext_asm:  ; ".ASM"
    .word '.', 'A', 'S', 'M', 0

; --- command table: name (2 words), handler ---
commands:
    .word 0x504C4548, 0x00000000, cmd_help     ; HELP
    .word 0x00524944, 0x00000000, cmd_dir      ; DIR
    .word 0x45505954, 0x00000000, cmd_type     ; TYPE
    .word 0x59504F43, 0x00000000, cmd_copy     ; COPY
    .word 0x004C4544, 0x00000000, cmd_del      ; DEL
    .word 0x004E4552, 0x00000000, cmd_ren      ; REN
    .word 0x4F484345, 0x00000000, cmd_echo     ; ECHO
    .word 0x00534C43, 0x00000000, cmd_cls      ; CLS
    .word 0x00524556, 0x00000000, cmd_ver      ; VER
    .word 0x004D454D, 0x00000000, cmd_mem      ; MEM
    .word 0x434C4143, 0x00000000, cmd_calc     ; CALC
    .word 0x4F4C4F43, 0x00000052, cmd_color    ; COLOR
    .word 0x4D524F46, 0x00005441, cmd_format   ; FORMAT
    .word 0x004D5341, 0x00000000, cmd_asm      ; ASM
    .word 0x4E414C54, 0x00000047, cmd_tlang    ; TLANG
    .word 0x4F504D49, 0x00005452, cmd_import   ; IMPORT
    .word 0x4F505845, 0x00005452, cmd_export   ; EXPORT
    .word 0x004D4552, 0x00000000, main         ; REM
    .word 0x54495845, 0x00000000, cmd_exit     ; EXIT
    .word 0

powers:
    .word 1000000000, 100000000, 10000000, 1000000, 100000
    .word 10000, 1000, 100, 10, 1, 0

; --- variables ---
stacktop: .word 0
dirend: .word 0                 ; disk address just past the directory
wlen:   .word 0                 ; bytes written to the new file
batch:  .word 0, 0              ; running batch file: entry, position
hblock: .space 5               ; control block for the `host` instruction
tname:  .space 13              ; the name of the T file, for its messages
ibuf:   .space IBUF_MAX+1       ; ASM numbers: a count, then the numbers
name1:  .space 3
name2:  .space 3
line:   .space LINEMAX+1

; --- the files a new disk starts with ---
s_autoexec: ; "AUTOEXEC.BAT"
    .word 0x4F545541, 0x43455845, 0x5441422E
starters:
    .word 0x4F545541, 0x43455845, 0x5441422E, 21, file0       ; AUTOEXEC.BAT
    .word 0x44414552, 0x542E454D, 0x00005458, 33, file1       ; README.TXT
    .word 0x4C4C4548, 0x53412E4F, 0x0000004D, 179, file2      ; HELLO.ASM
    .word 0
file0:      ; AUTOEXEC.BAT
    ;   @VER
    ;   @ECHO Type HELP
    .word 0x52455640, 0x4345400A, 0x54204F48, 0x20657079, 0x504C4548, 0x0000000A
file1:      ; README.TXT
    ;   Type ASM HELLO to run a program.
    .word 0x65707954, 0x4D534120, 0x4C454820, 0x74204F4C, 0x7572206F, 0x2061206E
    .word 0x676F7270, 0x2E6D6172, 0x0000000A
file2:      ; HELLO.ASM
    ;   .bits 8
    ;   .ram 8K
    ;       mov  a0, #msg
    ;   next:
    ;       ldr  a1, [a0]
    ;       cbz  a1, done
    ;       putc a1
    ;       add  a0, a0, #1
    ;       b    next
    ;   done:
    ;       hlt
    ;   .data
    ;   msg: .asciz "Hello from assembly!\n"
    .word 0x7469622E, 0x0A382073, 0x6D61722E, 0x0A4B3820, 0x20202020, 0x20766F6D
    .word 0x2C306120, 0x736D2320, 0x656E0A67, 0x0A3A7478, 0x20202020, 0x2072646C
    .word 0x2C316120, 0x30615B20, 0x20200A5D, 0x62632020, 0x6120207A, 0x64202C31
    .word 0x0A656E6F, 0x20202020, 0x63747570, 0x0A316120, 0x20202020, 0x20646461
    .word 0x2C306120, 0x2C306120, 0x0A312320, 0x20202020, 0x20202062, 0x78656E20
    .word 0x6F640A74, 0x0A3A656E, 0x20202020, 0x0A746C68, 0x7461642E, 0x736D0A61
    .word 0x2E203A67, 0x69637361, 0x4822207A, 0x6F6C6C65, 0x6F726620, 0x7361206D
    .word 0x626D6573, 0x5C21796C, 0x000A226E