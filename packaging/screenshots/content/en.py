"""The English demo library. Everything here is invented: no such courses, channels or videos exist."""
LANG = "en"
LIBRARY = "Lecture Notes"
FOLDERS = ["Economics", "Machine Learning", "Mathematics"]
SUBTITLES = {"language": "en", "label": "English"}

EIGEN = {
    "tldr": r"An eigenvector is a direction that a matrix only stretches, and its eigenvalue is the stretch factor. The lecture derives eigenvalues from the characteristic equation $\det(A-\lambda I)=0$, works through a 2×2 example, and shows how diagonalization turns matrix powers into powers of plain numbers.",
    "key_points": [
        r"An eigenvector $v$ keeps its direction under $A$: $Av=\lambda v$ with $v\neq 0$.",
        r"Eigenvalues are the roots of the characteristic polynomial $\det(A-\lambda I)$.",
        r"A real symmetric matrix has real eigenvalues and orthogonal eigenvectors.",
        r"Diagonalization $A=PDP^{-1}$ makes $A^k=PD^kP^{-1}$ cheap to compute.",
        r"Power iteration converges to the dominant eigenvector at the rate $|\lambda_2/\lambda_1|$.",
    ],
    # start, heading, outline line, paragraphs
    "sections": [
        (0, "Why eigenvectors matter", "The special directions of a matrix.", [
            "Welcome back. Today we meet one of the most useful ideas in all of linear algebra. Almost every matrix you will work with, in physics, statistics or machine learning, has a few special directions, and once you find them the matrix becomes easy to understand.",
            "By the end of the lecture you will be able to find those directions by hand, and you will know what a computer does when the matrix is too large for that."]),
        (185, "Matrices as maps", "What a 2×2 matrix does to the plane.", [
            r"Take $A=\begin{pmatrix}2&1\\1&2\end{pmatrix}$ and think of it as a machine that takes a vector and returns another one. Most vectors come out pointing somewhere new: the grid is sheared and stretched.",
            r"But look at $v$, which points along the diagonal. After the transformation it is still on the same dashed line. It got three times longer, and that is all that happened."]),
        (540, "The eigenvalue equation", "From the picture to an equation.", [
            r"Let us write the idea down. We want a nonzero vector $v$ and a scalar $\lambda$ such that multiplying by the matrix gives the same result as scaling by $\lambda$, that is, $Av=\lambda v$.",
            r"Move everything to one side and we get $(A-\lambda I)v=0$. A nonzero solution exists only when $A-\lambda I$ is singular, which means $\det(A-\lambda I)=0$."]),
        (905, "A worked 2×2 example", "Eigenvalues 3 and 1, with their eigenvectors.", [
            r"Back to our example. Subtract $\lambda$ from each diagonal entry of $A$ and take the determinant of what is left. The result is a quadratic polynomial $\lambda^2-4\lambda+3=0$, with roots $\lambda_1=3$ and $\lambda_2=1$.",
            r"Put each root back into $(A-\lambda I)v=0$ and you can read the eigenvectors off: one along the diagonal, one across it. As a check, the trace is the sum of the eigenvalues and the determinant is their product."]),
        (1350, "Diagonalization", "Eigenvectors as a basis.", [
            r"Here is why all this effort pays off. Put the eigenvectors side by side as the columns of a matrix $P$, and the eigenvalues on the diagonal of a matrix $D$. Then $A=PDP^{-1}$.",
            r"Now a power of $A$ costs almost nothing, because everything in the middle cancels: $A^k=PD^kP^{-1}$, and $D^k$ only raises plain numbers to a power."]),
        (1790, "Power iteration", "How a computer finds the largest eigenvalue.", [
            r"For large matrices we do not solve the characteristic polynomial at all. Instead we start from a random vector $x_0$ and repeatedly multiply by the matrix, normalising each time: $x_{k+1}=Ax_k/\|Ax_k\|$. The component along the dominant eigenvector grows fastest, so it takes over.",
            r"The plot shows the error on a log scale. Each step multiplies it by roughly $|\lambda_2/\lambda_1|$, so a ratio of one third gives fourteen correct digits in thirty steps, while a ratio of $0.8$ needs many more. The same idea, at enormous scale, is behind ranking web pages."]),
        (2260, "Recap", "The four things to remember.", [
            r"To recap: eigenvectors reveal the natural axes of a linear map, eigenvalues measure the stretch along them, and diagonalization turns hard matrix problems into easy scalar ones.",
            r"Next time we look at symmetric matrices, where the eigenvectors are always perpendicular to each other."]),
    ],
}

# slide, title, channel, video id, seconds, (month, day), folder, summary, transcript
NOTES = [
    ("eigen", "Linear Algebra: Eigenvalues and Eigenvectors", "Open Mathematics Lectures", "Eg3nVa1ue5x", 2896, (10, 26), "Mathematics", None, None),
    ("gradient", "Intro to Machine Learning: Gradient Descent", "Machine Learning Evenings", "Gr4d1entDsc", 2535, (10, 24), "Machine Learning", "Gradient descent walks downhill on the loss surface, one step against the gradient at a time.", "Imagine standing on a hillside in thick fog. You cannot see the valley, but you can feel which way the ground slopes, so you take a step downhill and feel again."),
    ("bayes", "Probability Basics: Bayes' Theorem", "Open Mathematics Lectures", "B4yesTh3orm", 2210, (10, 21), "Mathematics", "Bayes' theorem turns the probability of the evidence into the probability of the hypothesis.", "A test comes back positive. How worried should you be? The answer depends on how common the condition was before you took the test."),
    ("backprop", "Neural Networks from Scratch: Backpropagation", "Machine Learning Evenings", "B4ckPr0pNet", 3124, (10, 18), "Machine Learning", "Backpropagation applies the chain rule from the last layer back to the first.", "We have the loss at the output. Now we ask, for every weight in the network, how much a small change would move that loss."),
    ("organic", "Organic Chemistry: Reaction Mechanisms", "Chemistry at the Whiteboard", "Org4n1cMech", 2748, (10, 15), None, "Curved arrows follow the electrons from where they are to where they go.", "Do not memorise reactions one by one. Find the electrons that are free to move, find the atom that wants them, and draw the arrow."),
    ("market", "Microeconomics: Supply and Demand", "Economics in Plain Words", "Supp1yDemnd", 1985, (10, 12), "Economics", "A price settles where the quantity offered meets the quantity wanted.", "When the price rises, sellers offer more and buyers want less. Somewhere between them there is a price at which both sides agree."),
    ("partial", "Multivariable Calculus: Partial Derivatives", "Open Mathematics Lectures", "P4rtia1Derv", 2652, (10, 9), "Mathematics", "A partial derivative is the slope along one axis while the others stand still.", "Stand on the surface and face east. The slope in front of you is one partial derivative; turn north and you see the other."),
    ("harmonic", "Classical Mechanics: Harmonic Motion", "Physics by Hand", "H4rm0nicMot", 2417, (10, 6), None, "A restoring force proportional to the displacement gives sinusoidal motion.", "Pull the mass to the right and let go. The spring pulls it back, it overshoots, and the whole story repeats on the other side."),
]
RUNNING = ("thermo", "Thermodynamics: Entropy and the Second Law", "Physics by Hand", "3ntr0pyLaw2", 2740)
PREVIEW = ("chain", "Calculus: The Chain Rule Explained", "Calculus Open Lectures", "Ch41nRu1e9x", 1874,
           ["Today we differentiate functions that sit inside other functions.", "Think of it as two machines in a row: the output of the first is the input of the second."])
