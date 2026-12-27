// GL headers for the VR renderer: OpenGL ES 3.2 on the Quest, desktop GL (loaded through SDL) for the PC
// simulator, which runs the same code and compiles the same ES shaders where the driver allows.
#pragma once
#ifdef __ANDROID__
#include <EGL/egl.h>
#include <GLES3/gl32.h>
#include <GLES2/gl2ext.h>
#define GLAPIENTRY_ GL_APIENTRY
#else
#include <SDL.h>
#include <SDL_opengl.h>
#include <SDL_opengl_glext.h>
#define GLAPIENTRY_ APIENTRY
#endif

#ifndef GL_RGBA16F
#define GL_RGBA16F 0x881A
#endif

typedef void(GLAPIENTRY_* PFN_fbMultiview)(GLenum, GLenum, GLuint, GLint, GLint, GLsizei);
typedef void(GLAPIENTRY_* PFN_fbMultiviewMs)(GLenum, GLenum, GLuint, GLint, GLsizei, GLint, GLsizei);

#ifndef __ANDROID__
// Everything past GL 1.1 comes through SDL_GL_GetProcAddress.
#define GL_VR_FUNCS(F) \
    F(PFNGLCREATESHADERPROC, glCreateShader) F(PFNGLSHADERSOURCEPROC, glShaderSource) F(PFNGLCOMPILESHADERPROC, glCompileShader) \
    F(PFNGLGETSHADERIVPROC, glGetShaderiv) F(PFNGLGETSHADERINFOLOGPROC, glGetShaderInfoLog) F(PFNGLDELETESHADERPROC, glDeleteShader) \
    F(PFNGLCREATEPROGRAMPROC, glCreateProgram) F(PFNGLATTACHSHADERPROC, glAttachShader) F(PFNGLLINKPROGRAMPROC, glLinkProgram) \
    F(PFNGLGETPROGRAMIVPROC, glGetProgramiv) F(PFNGLGETPROGRAMINFOLOGPROC, glGetProgramInfoLog) F(PFNGLUSEPROGRAMPROC, glUseProgram) \
    F(PFNGLDELETEPROGRAMPROC, glDeleteProgram) F(PFNGLGETUNIFORMLOCATIONPROC, glGetUniformLocation) \
    F(PFNGLBINDATTRIBLOCATIONPROC, glBindAttribLocation) F(PFNGLUNIFORM1IPROC, glUniform1i) F(PFNGLUNIFORM1FPROC, glUniform1f) \
    F(PFNGLUNIFORM2FPROC, glUniform2f) F(PFNGLUNIFORM4FVPROC, glUniform4fv) F(PFNGLUNIFORMMATRIX4FVPROC, glUniformMatrix4fv) F(PFNGLGENVERTEXARRAYSPROC, glGenVertexArrays) \
    F(PFNGLBINDVERTEXARRAYPROC, glBindVertexArray) F(PFNGLDELETEVERTEXARRAYSPROC, glDeleteVertexArrays) F(PFNGLGENBUFFERSPROC, glGenBuffers) \
    F(PFNGLBINDBUFFERPROC, glBindBuffer) F(PFNGLBUFFERDATAPROC, glBufferData) F(PFNGLDELETEBUFFERSPROC, glDeleteBuffers) \
    F(PFNGLENABLEVERTEXATTRIBARRAYPROC, glEnableVertexAttribArray) F(PFNGLVERTEXATTRIBPOINTERPROC, glVertexAttribPointer) \
    F(PFNGLACTIVETEXTUREPROC, glActiveTexture) F(PFNGLGENERATEMIPMAPPROC, glGenerateMipmap) F(PFNGLBLENDEQUATIONPROC, glBlendEquation) \
    F(PFNGLBLENDFUNCSEPARATEPROC, glBlendFuncSeparate) F(PFNGLGENFRAMEBUFFERSPROC, glGenFramebuffers) \
    F(PFNGLDELETEFRAMEBUFFERSPROC, glDeleteFramebuffers) F(PFNGLBINDFRAMEBUFFERPROC, glBindFramebuffer) \
    F(PFNGLFRAMEBUFFERTEXTURE2DPROC, glFramebufferTexture2D) F(PFNGLFRAMEBUFFERTEXTURELAYERPROC, glFramebufferTextureLayer) \
    F(PFNGLCHECKFRAMEBUFFERSTATUSPROC, glCheckFramebufferStatus) F(PFNGLGENRENDERBUFFERSPROC, glGenRenderbuffers) \
    F(PFNGLDELETERENDERBUFFERSPROC, glDeleteRenderbuffers) F(PFNGLBINDRENDERBUFFERPROC, glBindRenderbuffer) \
    F(PFNGLRENDERBUFFERSTORAGEPROC, glRenderbufferStorage) F(PFNGLFRAMEBUFFERRENDERBUFFERPROC, glFramebufferRenderbuffer) \
    F(PFNGLBLITFRAMEBUFFERPROC, glBlitFramebuffer) F(PFNGLTEXIMAGE3DPROC, glTexImage3D) F(PFNGLCLEARDEPTHFPROC, glClearDepthf) F(PFNGLDRAWBUFFERSPROC, glDrawBuffers)
#define GL_VR_DECL(type, name) extern type jg_##name;
GL_VR_FUNCS(GL_VR_DECL)
#undef GL_VR_DECL
#ifndef GL_VR_NO_RENAME
#define glCreateShader jg_glCreateShader
#define glShaderSource jg_glShaderSource
#define glCompileShader jg_glCompileShader
#define glGetShaderiv jg_glGetShaderiv
#define glGetShaderInfoLog jg_glGetShaderInfoLog
#define glDeleteShader jg_glDeleteShader
#define glCreateProgram jg_glCreateProgram
#define glAttachShader jg_glAttachShader
#define glLinkProgram jg_glLinkProgram
#define glGetProgramiv jg_glGetProgramiv
#define glGetProgramInfoLog jg_glGetProgramInfoLog
#define glUseProgram jg_glUseProgram
#define glDeleteProgram jg_glDeleteProgram
#define glGetUniformLocation jg_glGetUniformLocation
#define glBindAttribLocation jg_glBindAttribLocation
#define glUniform1i jg_glUniform1i
#define glUniform1f jg_glUniform1f
#define glUniform2f jg_glUniform2f
#define glUniform4fv jg_glUniform4fv
#define glUniformMatrix4fv jg_glUniformMatrix4fv
#define glGenVertexArrays jg_glGenVertexArrays
#define glBindVertexArray jg_glBindVertexArray
#define glDeleteVertexArrays jg_glDeleteVertexArrays
#define glGenBuffers jg_glGenBuffers
#define glBindBuffer jg_glBindBuffer
#define glBufferData jg_glBufferData
#define glDeleteBuffers jg_glDeleteBuffers
#define glEnableVertexAttribArray jg_glEnableVertexAttribArray
#define glVertexAttribPointer jg_glVertexAttribPointer
#define glActiveTexture jg_glActiveTexture
#define glGenerateMipmap jg_glGenerateMipmap
#define glBlendEquation jg_glBlendEquation
#define glBlendFuncSeparate jg_glBlendFuncSeparate
#define glGenFramebuffers jg_glGenFramebuffers
#define glDeleteFramebuffers jg_glDeleteFramebuffers
#define glBindFramebuffer jg_glBindFramebuffer
#define glFramebufferTexture2D jg_glFramebufferTexture2D
#define glFramebufferTextureLayer jg_glFramebufferTextureLayer
#define glCheckFramebufferStatus jg_glCheckFramebufferStatus
#define glGenRenderbuffers jg_glGenRenderbuffers
#define glDeleteRenderbuffers jg_glDeleteRenderbuffers
#define glBindRenderbuffer jg_glBindRenderbuffer
#define glRenderbufferStorage jg_glRenderbufferStorage
#define glFramebufferRenderbuffer jg_glFramebufferRenderbuffer
#define glBlitFramebuffer jg_glBlitFramebuffer
#define glTexImage3D jg_glTexImage3D
#define glClearDepthf jg_glClearDepthf
#define glDrawBuffers jg_glDrawBuffers
#endif
#endif
