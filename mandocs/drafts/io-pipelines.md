<!--

_Title_: Externally-controlled input/output pipelines for side-effect-free data transformation
_Summary_: To keep Datalove code free of side effects I teach its driver
           to route input and output through a graph of scripts.

_ABTstract_

Datalove is for transforming data
but it has no I/O capabilities in the language.
To punt the issue of adding I/O capable abstractions directly to the language
I introduce the concept of I/O pipelines.
Datalove scripts declare their inputs and outputs and the driver
is responsible for orchestrating a graph of scripts to produce an I/O result.
This I/O may be over files, the network,
or application-specific events as in a UI framework.


-->
